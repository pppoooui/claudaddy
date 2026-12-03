import Foundation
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
    /// `"efi"` (default, boots standard arm64 Debian .raw images via VZEFIBootLoader) or `"linux"`.
    let bootMode: String?
    let kernelPath: String?
    let initrdPath: String?
    let efiVarsPath: String?
    let machineIdPath: String?
    let diskPath: String
    let cmdline: String?
    let cpus: Int
    let memoryMb: UInt64
    /// Inherited AF_UNIX SOCK_DGRAM file descriptor connected to Rust ZeroLeakGateway.
    /// When set, the VM has NO host NAT interface and 100% traffic goes through the gateway.
    let netSocketFd: Int32?
    /// Persistent per-profile locally-administered unicast MAC address (`02:xx:xx:xx:xx:xx`).
    let macAddress: String?
    let sharedDirs: [SharedDirSpec]
    /// Read-only per-profile config dir mounted at VirtioFS tag `claudaddy-config`
    /// carrying synced TZ, LANG, ANTHROPIC_BASE_URL port, and guest MCP config.
    let guestConfigDir: String?
    let statusFilePath: String?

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
        case statusFilePath = "status_file_path"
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

final class GuestVsockDelegate: NSObject, VZVirtioSocketListenerDelegate, @unchecked Sendable {
    func listener(
        _ listener: VZVirtioSocketListener,
        shouldAcceptNewConnection connection: VZVirtioSocketConnection,
        from socketDevice: VZVirtioSocketDevice
    ) -> Bool {
        fputs("[claudaddy-vz-helper] Accepted guest vsock connection on port \(connection.destinationPort)\n", stderr)
        return true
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
    let requestedMem = cfg.memoryMb * 1024 * 1024
    let clampedMem = max(
        VZVirtualMachineConfiguration.minimumAllowedMemorySize,
        min(requestedMem, VZVirtualMachineConfiguration.maximumAllowedMemorySize)
    )
    vmConfig.cpuCount = clampedCpus
    vmConfig.memorySize = clampedMem

    // 1. Platform + Bootloader (UEFI default for single-disk Debian arm64, or direct Linux kernel)
    let platform = VZGenericPlatformConfiguration()
    platform.machineIdentifier = loadOrCreateMachineIdentifier(at: cfg.machineIdPath)
    vmConfig.platform = platform

    let mode = (cfg.bootMode ?? "efi").lowercased()
    if mode == "linux", let kernel = cfg.kernelPath, !kernel.isEmpty {
        let bootLoader = VZLinuxBootLoader(kernelURL: URL(fileURLWithPath: kernel))
        if let initrd = cfg.initrdPath, !initrd.isEmpty {
            bootLoader.initialRamdiskURL = URL(fileURLWithPath: initrd)
        }
        bootLoader.commandLine = cfg.cmdline ?? "console=hvc0 root=/dev/vda1 ro fastboot arm64.nosme arm64.nosve net.ifnames=0"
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

    // 2. Virtio block storage (per-profile APFS CoW cloned Debian arm64 disk)
    // Use `.automatic` caching + `.full` synchronization (`F_FULLFSYNC`) so APFS CoW sparse extents
    // never hit `F_NOCACHE` EIO aborts while preserving strict crash-safe ext4 barrier durability.
    let diskURL = URL(fileURLWithPath: cfg.diskPath)
    let diskAttachment = try VZDiskImageStorageDeviceAttachment(
        url: diskURL,
        readOnly: false,
        cachingMode: .automatic,
        synchronizationMode: .full
    )
    vmConfig.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: diskAttachment)]

    // 3. VirtioFS shares:
    //    - `claudaddy-workspace`: ONLY user-authorized project folders
    //    - `claudaddy-config`: read-only per-profile runtime env (TZ, LANG, proxy port)
    var fsDevices: [VZDirectorySharingDeviceConfiguration] = []
    if !cfg.sharedDirs.isEmpty {
        var dirMap: [String: VZSharedDirectory] = [:]
        for item in cfg.sharedDirs {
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
    vmConfig.directorySharingDevices = fsDevices

    // 4. Zero-Leak Network Attachment: ONLY socketpair to Rust ZeroLeakGateway (NEVER host NAT!)
    if let netFd = cfg.netSocketFd, netFd >= 0 {
        let netDevice = VZVirtioNetworkDeviceConfiguration()
        if let macStr = cfg.macAddress, !macStr.isEmpty, let parsedMac = VZMACAddress(string: macStr) {
            netDevice.macAddress = parsedMac
        }
        let fh = FileHandle(fileDescriptor: netFd, closeOnDealloc: false)
        netDevice.attachment = VZFileHandleNetworkDeviceAttachment(fileHandle: fh)
        vmConfig.networkDevices = [netDevice]
    }

    // 5. Interactive Virtio Serial Console wired to stdin/stdout (bridges to embedded xterm.js)
    let serial = VZVirtioConsoleDeviceSerialPortConfiguration()
    serial.attachment = VZFileHandleSerialPortAttachment(
        fileHandleForReading: FileHandle.standardInput,
        fileHandleForWriting: FileHandle.standardOutput
    )
    vmConfig.serialPorts = [serial]

    // 6. Vsock + Entropy (intentionally omit VZVirtioTraditionalMemoryBalloonDeviceConfiguration:
    //    Apple Virtualization.framework balloon reclamation triggers guest page zeroing / kernel Oops
    //    on Apple Silicon Linux 6.1 under macOS memory pressure.)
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

guard VZVirtualMachine.isSupported else {
    fputs("[claudaddy-vz-helper] Virtualization.framework is not supported on this Mac.\n", stderr)
    exit(2)
}

let vmQueue = DispatchQueue(label: "com.claudaddy.vz.\(launchConfig.profileId)")
let delegate = VmDelegate(profileId: launchConfig.profileId, statusFilePath: launchConfig.statusFilePath)
let vsockDelegate = GuestVsockDelegate()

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

signal(SIGTERM, SIG_IGN)
signal(SIGINT, SIG_IGN)

let termSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: vmQueue)
termSource.setEventHandler {
    if vm.canRequestStop {
        try? vm.requestStop()
    } else {
        vm.stop { _ in exit(0) }
    }
}
termSource.resume()

let intSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: vmQueue)
intSource.setEventHandler {
    if vm.canRequestStop {
        try? vm.requestStop()
    } else {
        vm.stop { _ in exit(0) }
    }
}
intSource.resume()

vmQueue.async {
    if let sockDev = vm.socketDevices.first as? VZVirtioSocketDevice {
        let listener = VZVirtioSocketListener()
        listener.delegate = vsockDelegate
        sockDev.setSocketListener(listener, forPort: 5050)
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
