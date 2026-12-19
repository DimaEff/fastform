import XCTest
@testable import FastFormDemo

final class CapabilityTests: XCTestCase {
    private static let repositoryRoot: URL = {
        if let root = ProcessInfo.processInfo.environment["FASTFORM_REPO_ROOT"] {
            return URL(fileURLWithPath: root)
        }
        return URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }()

    private func allFiles(under directory: URL) -> [URL] {
        guard let enumerator = FileManager.default.enumerator(
            at: directory,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else {
            return []
        }
        var files: [URL] = []
        for case let url as URL in enumerator {
            if (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true {
                files.append(url)
            }
        }
        return files.sorted { $0.path < $1.path }
    }

    func testUnsupportedCapabilityIsSkippedWithReason() {
        let capabilities = CapabilitySet(features: [.metal])
        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: capabilities)
        let pencilPlugin = TestPlugin(
            makeDescriptor(
                "com.example.pencil",
                requires: PluginRequires(hostFeatures: [.pencil])
            )
        )
        let metalPlugin = TestPlugin(
            makeDescriptor(
                "com.example.metal",
                requires: PluginRequires(hostFeatures: [.metal])
            )
        )
        let states = registry.registerAll([
            PluginDeclaration(plugin: pencilPlugin),
            PluginDeclaration(plugin: metalPlugin),
        ])
        XCTAssertEqual(states[pencilPlugin.descriptor.id], .skipped(.unsupportedHostFeature(.pencil)))
        XCTAssertEqual(states[metalPlugin.descriptor.id], .mounted)
        XCTAssertEqual(registry.state(for: pencilPlugin.descriptor.id)?.reason.contains("pencil"), true)
        XCTAssertEqual(pencilPlugin.registerCalls, 0)
        XCTAssertTrue(registry.isAlive)
        XCTAssertNotNil(registry.contributions(for: metalPlugin.descriptor.id))
    }

    func testSimulatedCapabilitySetWithoutPencilSkipsPencilPlugin() {
        let simulated = CapabilitySet(features: [.metal, .surfaceEmbedded])
        XCTAssertFalse(simulated.contains(.pencil))
        XCTAssertTrue(simulated.contains(.metal))
        let resolver = CapabilityResolver(hostApi: .apiLevel1, capabilities: simulated)
        let descriptor = makeDescriptor(
            "com.example.pencil",
            requires: PluginRequires(hostFeatures: [.pencil])
        )
        XCTAssertEqual(resolver.evaluate(descriptor).outcome, .skipped(.unsupportedHostFeature(.pencil)))
        XCTAssertEqual(descriptor.tier, .t1Sandboxed)
        XCTAssertFalse(simulated.satisfies(descriptor.requires))
        XCTAssertTrue(CapabilitySet.all.satisfies(descriptor.requires))
    }

    func testCapabilityManifestHasNoDeviceModelStrings() throws {
        let banned = ["ipad", "iphone", "ipod", "macbook", "device_model", "device-model"]
        let directories = [
            Self.repositoryRoot.appendingPathComponent("contracts/schema"),
            Self.repositoryRoot.appendingPathComponent("contracts/examples"),
        ]
        var checked = 0
        for directory in directories {
            for url in allFiles(under: directory) {
                guard ["json", "toml"].contains(url.pathExtension) else { continue }
                let text = try String(contentsOf: url, encoding: .utf8).lowercased()
                for word in banned {
                    XCTAssertFalse(text.contains(word), "\(url.path) contains \(word)")
                }
                checked += 1
            }
        }
        XCTAssertGreaterThan(checked, 0)
        let capabilitySchema = try String(
            contentsOf: Self.repositoryRoot.appendingPathComponent("contracts/schema/capabilities.schema.json"),
            encoding: .utf8
        )
        XCTAssertTrue(capabilitySchema.contains("pencil"))
        XCTAssertTrue(capabilitySchema.contains("metal"))
        XCTAssertTrue(capabilitySchema.contains("surface:embedded"))
        XCTAssertTrue(capabilitySchema.contains("filesystem"))
        XCTAssertTrue(capabilitySchema.contains("wasm32"))
    }

    func testNoPerDevicePluginBuildArtifact() throws {
        let contracts = Self.repositoryRoot.appendingPathComponent("contracts")
        let banned = ["ipad", "iphone", "ipod", "air11", "air-11", "device-model", "device_model"]
        for url in allFiles(under: contracts) {
            let relative = url.path.replacingOccurrences(of: Self.repositoryRoot.path, with: "")
            let lower = relative.lowercased()
            for word in banned {
                XCTAssertFalse(lower.contains(word), "per-device artifact path: \(relative)")
            }
        }
        let schema = try String(
            contentsOf: Self.repositoryRoot.appendingPathComponent("contracts/schema/capabilities.schema.json"),
            encoding: .utf8
        )
        XCTAssertTrue(schema.contains("\"arm64\""))
        XCTAssertTrue(schema.contains("\"x86_64\""))
        XCTAssertTrue(schema.contains("\"wasm32\""))
        XCTAssertFalse(schema.contains("deviceList"))
        XCTAssertFalse(schema.contains("device_list"))

        let v2Example = try String(
            contentsOf: Self.repositoryRoot.appendingPathComponent("contracts/examples/v2/plugin/minimal.toml"),
            encoding: .utf8
        )
        XCTAssertTrue(v2Example.contains("kind = \"wasm-component\""))
        XCTAssertTrue(v2Example.contains("[host_requirements]"))
        let manifest = try PluginManifest.parse(toml: v2Example)
        XCTAssertEqual(manifest.hostRequirements.hostFeatures, [.pencil, .metal])
    }

    func testCapabilityResolverUsesOnlyCapabilities() throws {
        let source = try String(
            contentsOf: Self.repositoryRoot.appendingPathComponent("apps/ios/Sources/Shared/State/CapabilityResolver.swift"),
            encoding: .utf8
        ).lowercased()
        for word in ["ipad", "iphone", "ipod", "device_model", "devicemodel", "device model"] {
            XCTAssertFalse(source.contains(word), "resolver must not inspect \(word)")
        }
        let descriptor = makeDescriptor(
            "com.example.viewer",
            requires: PluginRequires(hostFeatures: [.pencil, .metal])
        )
        let full = CapabilityResolver(hostApi: .apiLevel1, capabilities: .all)
        let withoutPencil = CapabilityResolver(
            hostApi: .apiLevel1,
            capabilities: CapabilitySet(features: [.metal])
        )
        let withoutMetal = CapabilityResolver(
            hostApi: .apiLevel1,
            capabilities: CapabilitySet(features: [.pencil])
        )
        XCTAssertEqual(full.evaluate(descriptor).outcome, .supported)
        XCTAssertEqual(withoutPencil.evaluate(descriptor).outcome, .skipped(.unsupportedHostFeature(.pencil)))
        XCTAssertEqual(withoutMetal.evaluate(descriptor).outcome, .skipped(.unsupportedHostFeature(.metal)))
    }

    func testNativeCodeT1T2IsDenied() {
        XCTAssertFalse(PluginTier.t1Sandboxed.allowsNativeCode)
        XCTAssertFalse(PluginTier.t2Data.allowsNativeCode)
        XCTAssertFalse(PluginTier.t3Dev.allowsNativeCode)
        XCTAssertTrue(PluginTier.t0Builtin.allowsNativeCode)

        let registry = PluginContextRegistry(hostApi: .apiLevel1, capabilities: .all)
        let t1 = TestPlugin(makeDescriptor("com.example.native1", tier: .t1Sandboxed, nativeCode: true))
        let t2 = TestPlugin(makeDescriptor("com.example.native2", tier: .t2Data, nativeCode: true))
        let t3 = TestPlugin(makeDescriptor("com.example.native3", tier: .t3Dev, nativeCode: true))
        let t0 = TestPlugin(makeDescriptor("com.example.native0", tier: .t0Builtin, nativeCode: true))
        let states = registry.registerAll([
            PluginDeclaration(plugin: t1),
            PluginDeclaration(plugin: t2),
            PluginDeclaration(plugin: t3),
            PluginDeclaration(plugin: t0),
        ])
        XCTAssertEqual(states[t1.descriptor.id], .denied(.nativeCodeDenied))
        XCTAssertEqual(states[t2.descriptor.id], .denied(.nativeCodeDenied))
        XCTAssertEqual(states[t3.descriptor.id], .denied(.nativeCodeDenied))
        XCTAssertEqual(states[t0.descriptor.id], .mounted)
        XCTAssertTrue(registry.isAlive)
    }
}
