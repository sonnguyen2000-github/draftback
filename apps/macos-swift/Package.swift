// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Draftback",
    platforms: [
        .macOS(.v26)
    ],
    products: [
        .executable(name: "Draftback", targets: ["Draftback"])
    ],
    targets: [
        .systemLibrary(
            name: "CDraftbackFFI",
            path: "Sources/CDraftbackFFI"
        ),
        .executableTarget(
            name: "Draftback",
            dependencies: ["CDraftbackFFI"],
            path: "Sources/Draftback",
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
    ]
)
