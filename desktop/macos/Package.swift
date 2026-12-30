// swift-tools-version: 5.10
import PackageDescription

let package = Package(
    name: "RexyDesktop",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "RexyClient"),
        .testTarget(name: "RexyClientTests", dependencies: ["RexyClient"])
    ]
)

#if os(macOS)
package.targets.append(.systemLibrary(name: "CArchive"))
package.targets.append(
    .executableTarget(name: "RexyDesktop", dependencies: ["RexyClient", "CArchive"])
)
package.targets.append(
    .testTarget(name: "RexyDesktopTests", dependencies: ["RexyDesktop", "RexyClient"])
)
#endif
