// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Draftback",
    platforms: [
        .macOS(.v26)
    ],
    products: [
        .executable(name: "Draftback", targets: ["DraftbackDaemon"]),
        .executable(name: "DraftbackUI", targets: ["DraftbackUI"]),
    ],
    targets: [
        .systemLibrary(
            name: "CDraftbackFFI",
            path: "Sources/CDraftbackFFI"
        ),
        .executableTarget(
            name: "DraftbackDaemon",
            dependencies: ["CDraftbackFFI"],
            path: "Sources/DraftbackDaemon",
            swiftSettings: [
                .defaultIsolation(MainActor.self)
            ],
            linkerSettings: [
                .unsafeFlags(["-L../../target/debug"], .when(configuration: .debug)),
                .unsafeFlags(["-L../../target/release"], .when(configuration: .release)),
                .linkedLibrary("draftback_ffi"),
                .linkedLibrary("c++"),
                .linkedLibrary("z"),
                .linkedFramework("AppKit"),
                .linkedFramework("CoreGraphics"),
                .linkedFramework("ApplicationServices"),
                .linkedFramework("Security"),
                .linkedFramework("Carbon"),
                .linkedFramework("SystemConfiguration"),
                .linkedFramework("CoreFoundation"),
            ]
        ),
        .executableTarget(
            name: "DraftbackUI",
            dependencies: [],
            path: "Sources/DraftbackUI",
            swiftSettings: [
                .defaultIsolation(MainActor.self)
            ],
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("SwiftUI"),
            ]
        ),
    ]
)
