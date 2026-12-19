import XCTest
@testable import FastFormDemo

/// Descriptor fixture matrix and seeded invalid fixtures (plan/59 Task 9,
/// design/48 §3.8). Fixtures live in `contracts/ui/fixtures/`; seeded invalid
/// ones in `contracts/ui/fixtures/invalid/`.
final class DescriptorFixturesTests: XCTestCase {
    private enum DescriptorState: String, CaseIterable {
        case empty
        case drawing
        case toolSelected = "tool-selected"
        case selectionNonempty = "selection-nonempty"
        case embeddedSelected = "embedded-selected"
        case pluginPanelToolOptions = "plugin-panel-tool-options"
        case pluginError = "plugin-error"
        case unknownPanelKind = "unknown-panel-kind"
        case unavailableObject = "unavailable-object"
        case providerMissing = "provider-missing"
        case saving
        case saveError = "save-error"
        case recovery
        case presenceStub = "presence-stub"
        case libraryEmpty = "library-empty"
        case libraryPopulated = "library-populated"
        case exportDialog = "export-dialog"
        case confirmDialog = "confirm-dialog"

        var fixtureName: String { "state-\(rawValue).json" }
    }

    private enum ThemeUserInfoKey {
        static let theme = CodingUserInfoKey(rawValue: "fastform.test.theme")!
    }

    private static let fixturesDirectory: URL = {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repository root
        return root.appendingPathComponent("contracts/ui/fixtures", isDirectory: true)
    }()

    private func fixtureURL(_ name: String) -> URL {
        Self.fixturesDirectory.appendingPathComponent(name)
    }

    private func invalidFixtureData(_ name: String) throws -> Data {
        try Data(contentsOf: fixtureURL("invalid/\(name)"))
    }

    private func jsonFiles(in directory: URL) throws -> [URL] {
        let entries = try FileManager.default.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        )
        return entries
            .filter { $0.pathExtension == "json" }
            .filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
    }

    private func encode(_ node: UiNode, theme: String) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        encoder.userInfo[ThemeUserInfoKey.theme] = theme
        return try encoder.encode(node)
    }

    func testEveryUiFixtureDecodesAgainstSchema() throws {
        let files = try jsonFiles(in: Self.fixturesDirectory)
        XCTAssertFalse(files.isEmpty)
        for url in files {
            let data = try Data(contentsOf: url)
            let node = try UiNodeValidator.validate(data)
            let encoded = try DescriptorCodec.encode(node)
            XCTAssertEqual(
                try DescriptorCodec.canonical(encoded),
                try DescriptorCodec.canonical(data),
                "\(url.lastPathComponent) must re-encode identically"
            )
            let decodedAgain = try DescriptorCodec.decode(encoded)
            XCTAssertEqual(decodedAgain, node, url.lastPathComponent)
        }
    }

    func testDescriptorMatrixHasAllStates() throws {
        XCTAssertEqual(DescriptorState.allCases.count, 18)
        let files = try jsonFiles(in: Self.fixturesDirectory)
        let matrixNames = Set(files.map(\.lastPathComponent).filter { $0.hasPrefix("state-") })
        let expected = Set(DescriptorState.allCases.map(\.fixtureName))
        XCTAssertEqual(matrixNames, expected, "every semantic state has one matrix fixture")
        XCTAssertEqual(matrixNames.count, 18)

        for state in DescriptorState.allCases {
            let url = fixtureURL(state.fixtureName)
            let data = try Data(contentsOf: url)
            XCTAssertNoThrow(try UiNodeValidator.validate(data), state.fixtureName)
        }
    }

    func testDarkModeProducesIdenticalDescriptorJson() throws {
        for state in DescriptorState.allCases {
            let data = try Data(contentsOf: fixtureURL(state.fixtureName))
            let node = try UiNodeValidator.validate(data)
            let light = try encode(node, theme: "light")
            let dark = try encode(node, theme: "dark")
            XCTAssertEqual(light, dark, "\(state.fixtureName): theme is not part of UiNode")
            let text = String(decoding: light, as: UTF8.self)
            XCTAssertFalse(text.contains("\"theme\""), state.fixtureName)
            XCTAssertFalse(text.contains("\"layout\""), state.fixtureName)
            XCTAssertFalse(text.contains("\"#"), "\(state.fixtureName): no hex colors in descriptor")
        }
    }

    func testSlotSpoofingFixtureIsRejected() throws {
        for name in [
            "slot-spoofing-plugin-panel-under-canvas.json",
            "unknown-panel-zone.json",
            "unknown-panel-kind.json",
        ] {
            XCTAssertThrowsError(
                try UiNodeValidator.validate(invalidFixtureData(name)),
                "\(name) must be rejected by the validator"
            )
        }
        let mount = try Data(contentsOf: fixtureURL("plugin-panel-mount.json"))
        XCTAssertNoThrow(try UiNodeValidator.validate(mount))
    }

    func testDuplicateA11yIdFixtureIsRejected() throws {
        XCTAssertThrowsError(try UiNodeValidator.validate(invalidFixtureData("duplicate-a11y-id.json"))) { error in
            XCTAssertTrue("\(error)".contains("a11y"), "\(error)")
        }
        XCTAssertThrowsError(try UiNodeValidator.validate(invalidFixtureData("duplicate-panel-field-id.json")))
    }

    func testHostValueRefFromPanelFixtureIsRejected() throws {
        for name in [
            "panel-host-value-ref-camera-zoom.json",
            "panel-host-value-ref-history-can-undo.json",
        ] {
            XCTAssertThrowsError(
                try UiNodeValidator.validate(invalidFixtureData(name)),
                "\(name) must reject host value_ref paths in a panel"
            )
        }
        let valid = try Data(contentsOf: fixtureURL("state-plugin-panel-tool-options.json"))
        XCTAssertNoThrow(try UiNodeValidator.validate(valid))
    }

    func testUnknownLeafKindRendersPlaceholderFixture() throws {
        let data = try invalidFixtureData("unknown-leaf-kind.json")
        XCTAssertThrowsError(
            try UiNodeValidator.validate(data),
            "the closed LeafKind registry rejects unknown kinds"
        )
        let fallback = try XCTUnwrap(
            DescriptorFallback.decodeForRendering(data),
            "unknown leaf kind maps to a placeholder descriptor"
        )
        guard case .leaf(let leaf) = fallback.content else {
            return XCTFail("fallback is not a leaf")
        }
        XCTAssertEqual(leaf.kind, .placeholder)
        guard case .placeholder(let reasonKey, _, _) = leaf.fields else {
            return XCTFail("fallback does not carry placeholder fields")
        }
        XCTAssertEqual(reasonKey, DescriptorFallback.unknownKindReasonKey)
        XCTAssertNoThrow(try UiNodeValidator.validate(fallback))
    }
}
