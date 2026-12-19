import XCTest
@testable import FastFormDemo

final class HostRequirementsTests: XCTestCase {
    func testHostRequirementsSchema2RejectsUnknownOrDuplicateFeature() throws {
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        schema = 2
        [host_requirements]
        features = ["pencil", "teleport"]
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        schema = 2
        [host_requirements]
        features = ["pencil", "pencil"]
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        schema = 1
        [host_requirements]
        features = ["pencil"]
        """))
        let valid = try PluginManifest.parse(toml: """
        schema = 2
        [host_requirements]
        features = ["pencil", "metal"]
        """)
        XCTAssertEqual(valid.schema, 2)
        XCTAssertEqual(valid.hostRequirements.hostFeatures, [.pencil, .metal])
        let tooMany = (0..<17).map { _ in "\"pencil\"" }.joined(separator: ", ")
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [host_requirements]
        features = [\(tooMany)]
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [host_requirements]
        features = ["PENCIL"]
        """))
    }

    func testApiLevelIsExactEqualityNoRange() throws {
        let hostApi = AbiVersion.apiLevel1
        let manifest = try PluginManifest.parse(toml: "api_level = 1")
        XCTAssertEqual(manifest.apiLevel, hostApi)
        XCTAssertTrue(manifest.accepts(hostApi: hostApi))
        XCTAssertFalse(manifest.accepts(hostApi: .apiLevel2))

        XCTAssertThrowsError(try PluginManifest.parse(toml: "api_level = \">=1\""))
        XCTAssertThrowsError(try PluginManifest.parse(toml: "api_level = \"1\""))
        let sectioned = try PluginManifest.parse(toml: """
        [plugin]
        api_level = 1
        """)
        XCTAssertEqual(sectioned.apiLevel, hostApi)
        let optimizer = CapabilityResolver(hostApi: hostApi, capabilities: .all)
        XCTAssertEqual(
            optimizer.evaluate(makeDescriptor("com.example.a", hostApi: .apiLevel2)).outcome,
            .skipped(.hostApiMismatch)
        )
    }

    func testFilesystemIsPermissionNotHostFeature() throws {
        let manifest = try PluginManifest.parse(toml: """
        [permissions]
        filesystem = "data-dir"
        [host_requirements]
        features = ["pencil"]
        """)
        XCTAssertEqual(manifest.filesystem, "data-dir")
        XCTAssertEqual(manifest.hostRequirements.hostFeatures, [.pencil])

        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [host_requirements]
        features = ["filesystem"]
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [permissions]
        filesystem = "everywhere"
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [host_requirements]
        filesystem = "data-dir"
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [permissions]
        filesystem = "data-dir"
        [host_requirements]
        features = ["filesystem"]
        """))
    }

    func testArchIsArtifactConstraintNotCapability() throws {
        let manifest = try PluginManifest.parse(toml: """
        [artifact]
        arch = "wasm32"
        [host_requirements]
        features = ["metal"]
        """)
        XCTAssertEqual(manifest.artifactArch, "wasm32")
        XCTAssertEqual(manifest.hostRequirements.hostFeatures, [.metal])

        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [host_requirements]
        features = ["arch"]
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [artifact]
        arch = "ipad-air"
        """))
        XCTAssertThrowsError(try PluginManifest.parse(toml: """
        [capabilities]
        arch = "arm64"
        """))
        XCTAssertNil(HostFeature(rawValue: "arch"))
        XCTAssertNotNil(HostFeature(rawValue: "surface:embedded"))
    }

    func testSurfaceEmbeddedMapsToCapabilityAndPermission() throws {
        let mapping = try XCTUnwrap(CapabilityMapping(feature: .surfaceEmbedded))
        XCTAssertEqual(mapping.capabilityField, "capabilities.embedded")
        XCTAssertEqual(mapping.permissionField, "document.resources")
        XCTAssertEqual(mapping.permissionValue, "read")
        XCTAssertNil(CapabilityMapping(feature: .pencil))
        XCTAssertEqual(PluginRequires(hostFeatures: [.surfaceEmbedded]).mappedRequirements(), [mapping])

        let manifest = try PluginManifest.parse(toml: """
        [host_requirements]
        features = ["surface:embedded"]
        [capabilities]
        embedded = ["application/pdf"]
        document.resources = "read"
        """)
        XCTAssertNoThrow(try manifest.validateSemantics())
        XCTAssertEqual(manifest.embeddedMediaTypes, ["application/pdf"])
        XCTAssertEqual(manifest.documentResources, "read")

        let missingPermission = try PluginManifest.parse(toml: """
        [host_requirements]
        features = ["surface:embedded"]
        [capabilities]
        embedded = ["application/pdf"]
        document.resources = "none"
        """)
        XCTAssertThrowsError(try missingPermission.validateSemantics())

        let descriptor = makeDescriptor(
            "com.example.embedded",
            requires: PluginRequires(hostFeatures: [.surfaceEmbedded]),
            embeddedMediaTypes: ["application/pdf"],
            documentResources: "read"
        )
        let resolver = CapabilityResolver(hostApi: .apiLevel1, capabilities: .all)
        XCTAssertEqual(resolver.evaluate(descriptor).outcome, .supported)
        let missingEmbedded = makeDescriptor(
            "com.example.embedded",
            requires: PluginRequires(hostFeatures: [.surfaceEmbedded]),
            embeddedMediaTypes: [],
            documentResources: "read"
        )
        XCTAssertEqual(
            resolver.evaluate(missingEmbedded).outcome,
            .skipped(.capabilityPermissionMissing)
        )
    }

    func testHostRequirementsBumpUpdatesLockAndConfigHash() throws {
        let old = try PluginManifest.parse(toml: """
        schema = 2
        [plugin]
        id = "com.example.viewer"
        version = "1.0.0"
        api_level = 1
        tier = "community"
        [entry]
        kind = "wasm-component"
        [host_requirements]
        features = ["pencil"]
        """)
        let new = try PluginManifest.parse(toml: """
        schema = 2
        [plugin]
        id = "com.example.viewer"
        version = "1.0.0"
        api_level = 1
        tier = "community"
        [entry]
        kind = "wasm-component"
        [host_requirements]
        features = ["pencil", "metal"]
        """)
        XCTAssertNotEqual(old.configurationDigest, new.configurationDigest)
        XCTAssertTrue(old.requiresLockRegeneration(comparedTo: new))
        XCTAssertFalse(old.requiresLockRegeneration(comparedTo: old))
        XCTAssertEqual(old.lockRequirementLine, "host_requirements=pencil")
        XCTAssertEqual(new.lockRequirementLine, "host_requirements=metal,pencil")
        let root: URL = {
            if let root = ProcessInfo.processInfo.environment["FASTFORM_REPO_ROOT"] {
                return URL(fileURLWithPath: root)
            }
            return URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().deletingLastPathComponent()
        }()
        let example = try String(
            contentsOf: root.appendingPathComponent("contracts/examples/v2/plugin/minimal.toml"),
            encoding: .utf8
        )
        let parsed = try PluginManifest.parse(toml: example)
        XCTAssertTrue(parsed.hostRequirements.hostFeatures.contains(.pencil))
        XCTAssertTrue(parsed.hostRequirements.hostFeatures.contains(.metal))
        XCTAssertTrue(parsed.accepts(hostApi: AbiVersion(major: 1, minor: 0, patch: 0)))
    }
}
