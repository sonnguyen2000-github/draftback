// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "DraftbackSwift",
    platforms: [
        .macOS(.v26)
    ],
    products: [
        .executable(name: "DraftbackSwift", targets: ["DraftbackSwift"])
    ],
    targets: [
        .systemLibrary(
            name: "CDraftbackFFI",
            path: "Sources/CDraftbackFFI"
        ),
        .executableTarget(
            name: "DraftbackSwift",
            dependencies: ["CDraftbackFFI"],
            path: "Sources/DraftbackSwift",
            swiftSettings: [
                .defaultIsolation(MainActor.self)
            ],
            linkerSettings: [
                .unsafeFlags(["-L../../target/debug"]),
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
