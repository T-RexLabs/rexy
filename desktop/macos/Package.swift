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
package.dependencies.append(.package(url: "https://github.com/jpsim/Yams.git", exact: "6.1.0"))
package.targets.append(.systemLibrary(name: "CArchive"))
var desktopDependencies: [Target.Dependency] = ["RexyClient", "CArchive", "Yams"]
#if compiler(>=6.2)
package.dependencies.append(.package(url: "https://github.com/migueldeicaza/SwiftTerm.git", exact: "1.99.6"))
desktopDependencies.append(.product(name: "SwiftTerm", package: "SwiftTerm"))
package.dependencies.append(.package(url: "https://github.com/2389-research/MermaidKit.git", exact: "2.13.0"))
desktopDependencies += [
    .product(name: "MermaidLayout", package: "MermaidKit"),
    .product(name: "MermaidRender", package: "MermaidKit")
]
#endif
package.targets.append(
    .executableTarget(name: "RexyDesktop", dependencies: desktopDependencies)
)
package.targets.append(
    .testTarget(name: "RexyDesktopTests", dependencies: ["RexyDesktop", "RexyClient"])
)
#endif
