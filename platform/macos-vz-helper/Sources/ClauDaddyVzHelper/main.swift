import Darwin
import Foundation
import IOKit
import IOKit.pwr_mgt
import Virtualization

// MARK: - Launch Configuration Contract (JSON from Rust MacVzBackend)

struct SharedDirSpec: Codable {
    let hostPath: String
    let guestName: String
    let readOnly: Bool

    enum CodingKeys: String, CodingKey {
        case hostPath = "host_path"
        case guestName = "guest_name"
        case readOnly = "read_only"
    }
}

struct VmLaunchConfig: Codable {
    let profileId: String
    let bootMode: String?
    let kernelPath: String?
    let initrdPath: String?
    let efiVarsPath: String?
    let machineIdPath: String?
    let diskPath: String
    let cmdline: String?
    let cpus: Int
    let memoryMb: UInt64
    let netSocketFd: Int32?
    let macAddress: String?
    let sharedDirs: [SharedDirSpec]
    let guestConfigDir: String?
    let sharedClaudeDir: String?
    let statusFilePath: String?
    /// Host AF_UNIX stream socket served by Rust AppleHostBridge for vsock port 5050 MCP relay.
    let appleBridgeSocketPath: String?

    enum CodingKeys: String, CodingKey {
        case profileId = "profile_id"
        case bootMode = "boot_mode"
        case kernelPath = "kernel_path"
        case initrdPath = "initrd_path"
        case efiVarsPath = "efi_vars_path"
        case machineIdPath = "machine_id_path"
        case diskPath = "disk_path"
        case cmdline
        case cpus
        case memoryMb = "memory_mb"
        case netSocketFd = "net_socket_fd"
        case macAddress = "mac_address"
        case sharedDirs = "shared_dirs"
        case guestConfigDir = "guest_config_dir"
        case sharedClaudeDir = "shared_claude_dir"
        case statusFilePath = "status_file_path"
        case appleBridgeSocketPath = "apple_bridge_socket_path"
    }
}

struct HostCapabilities: Codable {
    let supported: Bool
    let arch: String
    let minCpus: Int
    let maxCpus: Int
    let minMemoryMb: UInt64
    let maxMemoryMb: UInt64

    enum CodingKeys: String, CodingKey {
        case supported
        case arch
        case minCpus = "min_cpus"
        case maxCpus = "max_cpus"
        case minMemoryMb = "min_memory_mb"
        case maxMemoryMb = "max_memory_mb"
    }
}

enum HelperConfigError: Error, LocalizedError {
    case duplicateSharedDirName(String)

    var errorDescription: String? {
        switch self {
        case .duplicateSharedDirName(let name):
            return "Duplicate VirtioFS guest directory name '\(name)' rejected to prevent silent overwrite"
        }
    }
}

// MARK: - VM Lifecycle Delegate

final class VmDelegate: NSObject, VZVirtualMachineDelegate, @unchecked Sendable {
    let profileId: String
    let statusFilePath: String?

    init(profileId: String, statusFilePath: String?) {
        self.profileId = profileId
        self.statusFilePath = statusFilePath
    }

    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        writeStatus("stopped", message: "guest halted cleanly")
        exit(0)
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        writeStatus("error", message: error.localizedDescription)
        fputs("[claudaddy-vz-helper] VM stopped with error: \(error.localizedDescription)\n", stderr)
        exit(1)
    }

    func writeStatus(_ state: String, message: String? = nil) {
        guard let path = statusFilePath else { return }
        let payload: [String: String] = [
            "profile_id": profileId,
            "state": state,
            "message": message ?? ""
        ]
        if let data = try? JSONSerialization.data(withJSONObject: payload, options: []) {
            try? data.write(to: URL(fileURLWithPath: path), options: .atomic)
        }
    }
}

// MARK: - Vsock Port 5050 <-> Host Unix Socket Bidirectional Bridge (Apple Host Bridge MCP)

func connectUnixStream(path: String) -> Int32? {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return nil }

    var addr = sockaddr_un()
    addr.sun_family = sa_family_t(AF_UNIX)
    let pathBytes = Array(path.utf8)
    let maxLen = MemoryLayout.size(ofValue: addr.sun_path) - 1
    guard !pathBytes.isEmpty, pathBytes.count <= maxLen else {
        close(fd)
        return nil
    }
    withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
        ptr.withMemoryRebound(to: UInt8.self, capacity: maxLen + 1) { dst in
            for (idx, byte) in pathBytes.enumerated() {
                dst[idx] = byte
            }
            dst[pathBytes.count] = 0
        }
    }

    let addrLen = socklen_t(MemoryLayout<sa_family_t>.size + pathBytes.count + 2)
    let rc = withUnsafePointer(to: &addr) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
            connect(fd, sockPtr, addrLen)
        }
    }
    if rc != 0 {
        close(fd)
        return nil
    }
    return fd
}

func pumpAllBytes(from srcFd: Int32, to dstFd: Int32) -> Bool {
    var buf = [UInt8](repeating: 0, count: 16384)
    while true {
        let n = buf.withUnsafeMutableBytes { raw in
            read(srcFd, raw.baseAddress, raw.count)
        }
        if n == 0 {
            return true
        }
        if n < 0 {
            if errno == EINTR {
                continue
            }
            return false
        }
        var written = 0
        while written < n {
            let w = buf.withUnsafeBytes { raw in
                write(dstFd, raw.baseAddress!.advanced(by: written), n - written)
            }
            if w < 0 {
                if errno == EINTR {
                    continue
                }
                return false
            }
            if w == 0 {
                return false
            }
            written += w
        }
    }
}

final class GuestVsockDelegate: NSObject, VZVirtioSocketListenerDelegate, @unchecked Sendable {
    private static let maxConcurrentConnections = 16
    let bridgeSocketPath: String?
    private let lock = NSLock()
    private var activeConnections: [UUID: VZVirtioSocketConnection] = [:]

    init(bridgeSocketPath: String?) {
        self.bridgeSocketPath = bridgeSocketPath
    }

    func listener(
        _ listener: VZVirtioSocketListener,
        shouldAcceptNewConnection connection: VZVirtioSocketConnection,
        from socketDevice: VZVirtioSocketDevice
    ) -> Bool {
        guard let sockPath = bridgeSocketPath, !sockPath.isEmpty else {
            fputs("[claudaddy-vz-helper] Rejected vsock port \(connection.destinationPort): Apple Host Bridge disabled\n", stderr)
            return false
        }

        let connId = UUID()
        lock.lock()
        if activeConnections.count >= Self.maxConcurrentConnections {
            lock.unlock()
            fputs("[claudaddy-vz-helper] Rejected vsock port \(connection.destinationPort): max concurrent connections (\(Self.maxConcurrentConnections)) reached\n", stderr)
            return false
        }
        activeConnections[connId] = connection
        lock.unlock()

        guard let hostFd = connectUnixStream(path: sockPath) else {
            lock.lock()
            activeConnections.removeValue(forKey: connId)
            lock.unlock()
            fputs("[claudaddy-vz-helper] Failed to connect host Apple bridge socket \(sockPath)\n", stderr)
            return false
        }

        let vsockFd = connection.fileDescriptor
        fputs("[claudaddy-vz-helper] Bridging guest vsock port \(connection.destinationPort) <-> \(sockPath)\n", stderr)

        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            let cleanEof = pumpAllBytes(from: vsockFd, to: hostFd)
            if cleanEof {
                shutdown(hostFd, SHUT_WR)
            } else {
                shutdown(hostFd, SHUT_RDWR)
                shutdown(vsockFd, SHUT_RDWR)
            }
            group.leave()
        }

        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            _ = pumpAllBytes(from: hostFd, to: vsockFd)
            // Once the host bridge stops writing (connection closed/errored), tear down both
            // directions so the reverse read thread unblocks immediately and never leaks.
            shutdown(vsockFd, SHUT_RDWR)
            shutdown(hostFd, SHUT_RDWR)
            group.leave()
        }

        group.notify(queue: DispatchQueue.global(qos: .utility)) { [weak self] in
            close(hostFd)
            connection.close()
            guard let self else { return }
            self.lock.lock()
            self.activeConnections.removeValue(forKey: connId)
            self.lock.unlock()
        }
        return true
    }
}

// MARK: - macOS Host Sleep / Wake Resilience Observer (IOKit)

final class HostPowerObserver: @unchecked Sendable {
    private let profileId: String
    private let vm: VZVirtualMachine
    private let delegate: VmDelegate
    private let queue: DispatchQueue
    private var notifyPort: IONotificationPortRef?
    private var notifier: io_object_t = 0
    private var rootPort: io_connect_t = 0

    init(profileId: String, vm: VZVirtualMachine, delegate: VmDelegate, queue: DispatchQueue) {
        self.profileId = profileId
        self.vm = vm
        self.delegate = delegate
        self.queue = queue
    }

    func start() {
        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        var portRef: IONotificationPortRef?
        let root = IORegisterForSystemPower(
            selfPtr,
            &portRef,
            { refCon, _, messageType, messageArgument in
                guard let refCon else { return }
                let observer = Unmanaged<HostPowerObserver>.fromOpaque(refCon).takeUnretainedValue()
                observer.handlePowerMessage(type: messageType, argument: messageArgument)
            },
            &notifier
        )
        guard root != 0, let port = portRef else {
            fputs("[claudaddy-vz-helper] Warning: failed to register IOKit sleep/wake observer\n", stderr)
            return
        }
        rootPort = root
        notifyPort = port
        IONotificationPortSetDispatchQueue(port, queue)
    }

    private func handlePowerMessage(type messageType: natural_t, argument: UnsafeMutableRawPointer?) {
        // IOKit power message constants (kIOMessageCanSystemSleep / WillSleep / HasPoweredOn)
        let kCanSystemSleep: natural_t = 0xE0000270
        let kSystemWillSleep: natural_t = 0xE0000280
        let kSystemHasPoweredOn: natural_t = 0xE0000300

        switch messageType {
        case kCanSystemSleep, kSystemWillSleep:
            if messageType == kSystemWillSleep {
                fputs("[claudaddy-vz-helper] Host entering sleep for VM '\(profileId)'\n", stderr)
            }
            if rootPort != 0, let arg = argument {
                IOAllowPowerChange(rootPort, Int(bitPattern: arg))
            }
        case kSystemHasPoweredOn:
            fputs("[claudaddy-vz-helper] Host woke from sleep; checking VM '\(profileId)' (state=\(vm.state.rawValue))\n", stderr)
            if vm.state == .paused && vm.canResume {
                vm.resume { result in
                    switch result {
                    case .success:
                        self.delegate.writeStatus("running", message: "vm resumed after host wake")
                        fputs("[claudaddy-vz-helper] VM '\(self.profileId)' resumed cleanly after host wake.\n", stderr)
                    case .failure(let error):
                        fputs("[claudaddy-vz-helper] VM '\(self.profileId)' failed to resume after host wake: \(error.localizedDescription)\n", stderr)
                    }
                }
            } else if vm.state == .running {
                delegate.writeStatus("running", message: "host woke from sleep")
            }
        default:
            break
        }
    }
}

// MARK: - Entry Point

func printCapabilitiesAndExit() -> Never {
    let caps = HostCapabilities(
        supported: VZVirtualMachine.isSupported,
        arch: "arm64",
        minCpus: VZVirtualMachineConfiguration.minimumAllowedCPUCount,
        maxCpus: VZVirtualMachineConfiguration.maximumAllowedCPUCount,
        minMemoryMb: VZVirtualMachineConfiguration.minimumAllowedMemorySize / (1024 * 1024),
        maxMemoryMb: VZVirtualMachineConfiguration.maximumAllowedMemorySize / (1024 * 1024)
    )
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    if let data = try? encoder.encode(caps), let str = String(data: data, encoding: .utf8) {
        print(str)
    }
    exit(caps.supported ? 0 : 2)
}

func loadOrCreateMachineIdentifier(at path: String?) -> VZGenericMachineIdentifier {
    if let path = path {
        let url = URL(fileURLWithPath: path)
        if let data = try? Data(contentsOf: url),
           let id = VZGenericMachineIdentifier(dataRepresentation: data) {
            return id
        }
        let fresh = VZGenericMachineIdentifier()
        try? fresh.dataRepresentation.write(to: url, options: .atomic)
        return fresh
    }
    return VZGenericMachineIdentifier()
}

func buildVmConfiguration(from cfg: VmLaunchConfig) throws -> VZVirtualMachineConfiguration {
    let vmConfig = VZVirtualMachineConfiguration()

    let clampedCpus = max(
        VZVirtualMachineConfiguration.minimumAllowedCPUCount,
        min(cfg.cpus, VZVirtualMachineConfiguration.maximumAllowedCPUCount)
    )
    let safeMemoryMb = min(max(cfg.memoryMb, 512), 65536)
    let requestedMem = safeMemoryMb * 1024 * 1024
    let clampedMem = max(
        VZVirtualMachineConfiguration.minimumAllowedMemorySize,
        min(requestedMem, VZVirtualMachineConfiguration.maximumAllowedMemorySize)
    )
    vmConfig.cpuCount = clampedCpus
    vmConfig.memorySize = clampedMem

    let platform = VZGenericPlatformConfiguration()
    platform.machineIdentifier = loadOrCreateMachineIdentifier(at: cfg.machineIdPath)
    vmConfig.platform = platform

    let mode = (cfg.bootMode ?? "efi").lowercased()
    if mode == "linux", let kernel = cfg.kernelPath, !kernel.isEmpty {
        let bootLoader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: kernel))
        if let initrd = cfg.initrdPath, !initrd.isEmpty {
            bootLoader.initialRamdiskURL = URL(fileURLWithPath: initrd)
        }
        bootLoader.commandLine = cfg.cmdline ?? "console=hvc0 root=/dev/vda1 rw fastboot arm64.nosme arm64.nosve net.ifnames=0"
        vmConfig.bootLoader = bootLoader
    } else {
        let efiBoot = VZEFIBootLoader()
        let varsPath = cfg.efiVarsPath ?? (cfg.diskPath + ".efi-vars")
        let varsURL = URL(fileURLWithPath: varsPath)
        if FileManager.default.fileExists(atPath: varsPath) {
            efiBoot.variableStore = VZEFIVariableStore(url: varsURL)
        } else {
            efiBoot.variableStore = try VZEFIVariableStore(creatingVariableStoreAt: varsURL)
        }
        vmConfig.bootLoader = efiBoot
    }

    let diskURL = URL(fileURLWithPath: cfg.diskPath)
    let diskAttachment = try VZDiskImageStorageDeviceAttachment(
        url: diskURL,
        readOnly: false,
        cachingMode: .automatic,
        synchronizationMode: .full
    )
    vmConfig.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: diskAttachment)]

    var fsDevices: [VZDirectorySharingDeviceConfiguration] = []
    if !cfg.sharedDirs.isEmpty {
        var dirMap: [String: VZSharedDirectory] = [:]
        for item in cfg.sharedDirs {
            if dirMap[item.guestName] != nil {
                throw HelperConfigError.duplicateSharedDirName(item.guestName)
            }
            let url = URL(fileURLWithPath: item.hostPath)
            dirMap[item.guestName] = VZSharedDirectory(url: url, readOnly: item.readOnly)
        }
        let share = VZMultipleDirectoryShare(directories: dirMap)
        let fsConfig = VZVirtioFileSystemDeviceConfiguration(tag: "claudaddy-workspace")
        fsConfig.share = share
        fsDevices.append(fsConfig)
    }
    if let configDir = cfg.guestConfigDir, !configDir.isEmpty {
        let share = VZSingleDirectoryShare(
            directory: VZSharedDirectory(url: URL(fileURLWithPath: configDir), readOnly: true)
        )
        let cfgFs = VZVirtioFileSystemDeviceConfiguration(tag: "claudaddy-config")
        cfgFs.share = share
        fsDevices.append(cfgFs)
    }
    if let sharedClaudeDir = cfg.sharedClaudeDir, !sharedClaudeDir.isEmpty {
        let share = VZSingleDirectoryShare(
            directory: VZSharedDirectory(url: URL(fileURLWithPath: sharedClaudeDir), readOnly: true)
        )
        let claudeFs = VZVirtioFileSystemDeviceConfiguration(tag: "claudaddy-claude")
        claudeFs.share = share
        fsDevices.append(claudeFs)
    }
    vmConfig.directorySharingDevices = fsDevices

    if let netFd = cfg.netSocketFd, netFd >= 0 {
        let netDevice = VZVirtioNetworkDeviceConfiguration()
        if let macStr = cfg.macAddress, !macStr.isEmpty, let parsedMac = VZMACAddress(string: macStr) {
            netDevice.macAddress = parsedMac
        }
        let fh = FileHandle(fileDescriptor: netFd, closeOnDealloc: false)
        netDevice.attachment = VZFileHandleNetworkDeviceAttachment(fileHandle: fh)
        vmConfig.networkDevices = [netDevice]
    }

    let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
    serial.attachment = VZFileHandleSerialPortAttachment(
        fileHandleForReading: FileHandle.standardInput,
        fileHandleForWriting: FileHandle.standardOutput
    )
    vmConfig.serialPorts = [serial]

    vmConfig.socketDevices = [VZVirtioSocketDeviceConfiguration()]
    vmConfig.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]

    try vmConfig.validate()
    return vmConfig
}

// Parse CLI arguments
let args = CommandLine.arguments
if args.contains("--check") {
    printCapabilitiesAndExit()
}

guard let cfgFlagIdx = args.firstIndex(of: "--config"), cfgFlagIdx + 1 < args.count else {
    fputs("Usage: claudaddy-vz-helper --check | --config <launch-config.json>\n", stderr)
    exit(64)
}

let configPath = args[cfgFlagIdx + 1]
let configData: Data
do {
    configData = try Data(contentsOf: URL(fileURLWithPath: configPath))
} catch {
    fputs("[claudaddy-vz-helper] Failed to read config \(configPath): \(error)\n", stderr)
    exit(66)
}

let launchConfig: VmLaunchConfig
do {
    launchConfig = try JSONDecoder().decode(VmLaunchConfig.self, from: configData)
} catch {
    fputs("[claudaddy-vz-helper] Invalid launch config JSON: \(error)\n", stderr)
    exit(65)
}

// Acquire cross-process advisory flock on <vm_dir>/vm.lock (or explicit --vm-lock <path>)
// and hold the file descriptor open for the entire lifetime of this helper process.
func acquireVmLock(at path: String) -> Int32 {
    let lockUrl = URL(fileURLWithPath: path)
    let parentUrl = lockUrl.deletingLastPathComponent()
    try? FileManager.default.createDirectory(at: parentUrl, withIntermediateDirectories: true)

    let fd = open(path, O_CREAT | O_RDWR, S_IRUSR | S_IWUSR)
    if fd < 0 {
        fputs("[claudaddy-vz-helper] Failed to open VM lock file \(path): errno=\(errno)\n", stderr)
        exit(73)
    }
    let flags = fcntl(fd, F_GETFD)
    if flags >= 0 {
        _ = fcntl(fd, F_SETFD, flags | FD_CLOEXEC)
    }
    if flock(fd, LOCK_EX | LOCK_NB) != 0 {
        let err = errno
        close(fd)
        fputs("[claudaddy-vz-helper] VM lock '\(path)' is already held by another running VM process (errno=\(err)). Refusing to double-boot disk.\n", stderr)
        exit(73)
    }
    return fd
}

let explicitVmLockPath: String? = {
    if let idx = args.firstIndex(of: "--vm-lock"), idx + 1 < args.count {
        return args[idx + 1]
    }
    return nil
}()
let resolvedVmLockPath: String = explicitVmLockPath
    ?? URL(fileURLWithPath: launchConfig.diskPath)
        .deletingLastPathComponent()
        .appendingPathComponent("vm.lock")
        .path
let vmLockFd: Int32 = acquireVmLock(at: resolvedVmLockPath)
_ = vmLockFd // Keep lock FD open until process exits so OS kernel releases flock on exit/crash.

guard VZVirtualMachine.isSupported else {
    fputs("[claudaddy-vz-helper] Virtualization.framework is not supported on this Mac.\n", stderr)
    exit(2)
}

signal(SIGPIPE, SIG_IGN)
let initialParentPid = getppid()
let vmQueue = DispatchQueue(label: "com.claudaddy.vz.\(launchConfig.profileId)")
let delegate = VmDelegate(profileId: launchConfig.profileId, statusFilePath: launchConfig.statusFilePath)
let vsockDelegate = GuestVsockDelegate(bridgeSocketPath: launchConfig.appleBridgeSocketPath)
nonisolated(unsafe) let vsockListener = VZVirtioSocketListener()
vsockListener.delegate = vsockDelegate

let vmConfig: VZVirtualMachineConfiguration
do {
    vmConfig = try buildVmConfiguration(from: launchConfig)
} catch {
    delegate.writeStatus("error", message: error.localizedDescription)
    fputs("[claudaddy-vz-helper] Configuration error: \(error)\n", stderr)
    exit(1)
}

nonisolated(unsafe) let vm = VZVirtualMachine(configuration: vmConfig, queue: vmQueue)
vm.delegate = delegate
let powerObserver = HostPowerObserver(
    profileId: launchConfig.profileId,
    vm: vm,
    delegate: delegate,
    queue: vmQueue
)
powerObserver.start()

nonisolated(unsafe) var isShuttingDown = false
func requestGracefulStopAndExit(reason: String) {
    if isShuttingDown {
        return
    }
    isShuttingDown = true
    fputs("[claudaddy-vz-helper] Stopping VM '\(launchConfig.profileId)': \(reason)\n", stderr)

    let forceStop: @Sendable () -> Void = {
        vmQueue.asyncAfter(deadline: .now() + .seconds(2)) {
            exit(0)
        }
        if vm.canStop {
            vm.stop { _ in exit(0) }
        } else {
            exit(0)
        }
    }

    if vm.canRequestStop {
        do {
            try vm.requestStop()
            vmQueue.asyncAfter(deadline: .now() + .seconds(5)) {
                forceStop()
            }
        } catch {
            fputs("[claudaddy-vz-helper] requestStop failed (\(error.localizedDescription)); falling back to vm.stop\n", stderr)
            forceStop()
        }
    } else {
        forceStop()
    }
}

signal(SIGTERM, SIG_IGN)
signal(SIGINT, SIG_IGN)

let termSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: vmQueue)
termSource.setEventHandler {
    requestGracefulStopAndExit(reason: "received SIGTERM")
}
termSource.resume()

let intSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: vmQueue)
intSource.setEventHandler {
    requestGracefulStopAndExit(reason: "received SIGINT")
}
intSource.resume()

let parentExitSource = DispatchSource.makeProcessSource(
    identifier: initialParentPid,
    eventMask: .exit,
    queue: vmQueue
)
parentExitSource.setEventHandler {
    requestGracefulStopAndExit(reason: "parent process \(initialParentPid) exited")
}
parentExitSource.resume()

// Handle race where parent already exited before DispatchSource was armed.
if getppid() == 1 || getppid() != initialParentPid {
    fputs("[claudaddy-vz-helper] Parent process already exited before VM start; exiting.\n", stderr)
    exit(0)
}

vmQueue.async {
    if let sockDev = vm.socketDevices.first as? VZVirtioSocketDevice {
        sockDev.setSocketListener(vsockListener, forPort: 5050)
    }

    vm.start { result in
        switch result {
        case .success:
            delegate.writeStatus("running", message: "vm booted")
            fputs("[claudaddy-vz-helper] VM '\(launchConfig.profileId)' booted successfully.\n", stderr)
        case .failure(let error):
            delegate.writeStatus("error", message: error.localizedDescription)
            fputs("[claudaddy-vz-helper] Failed to boot VM: \(error.localizedDescription)\n", stderr)
            exit(1)
        }
    }
}

dispatchMain()
