// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ClauDaddyVzHelper",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "claudaddy-vz-helper", targets: ["ClauDaddyVzHelper"])
    ],
    targets: [
        .executableTarget(
            name: "ClauDaddyVzHelper",
            path: "Sources/ClauDaddyVzHelper",
            linkerSettings: [
                .linkedFramework("Virtualization"),
                .linkedFramework("Foundation"),
                .linkedFramework("IOKit")
            ]
        )
    ]
)
