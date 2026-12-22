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
        case exportFrame = "export-frame"
        case restyle
        case importError = "import-error"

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
        XCTAssertEqual(DescriptorState.allCases.count, 21)
        let files = try jsonFiles(in: Self.fixturesDirectory)
        let matrixNames = Set(files.map(\.lastPathComponent).filter { $0.hasPrefix("state-") })
        let expected = Set(DescriptorState.allCases.map(\.fixtureName))
        XCTAssertEqual(matrixNames, expected, "every semantic state has one matrix fixture")
        XCTAssertEqual(matrixNames.count, 21)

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

    func testExportDialogFixtureIdsMatchPresenter() throws {
        let fixtureData = try Data(contentsOf: fixtureURL("state-export-dialog.json"))
        let fixtureNode = try UiNodeValidator.validate(fixtureData)
        let presenterNode = ExportPresenter.dialogNode(
            state: UiState(objectCount: 1)
        )
        XCTAssertNoThrow(try UiNodeValidator.validate(presenterNode))
        let fixtureNodes = nodeIndex(fixtureNode)
        let presenterNodes = nodeIndex(presenterNode)
        XCTAssertEqual(
            Set(fixtureNodes.keys),
            Set(presenterNodes.keys),
            "fixture and presenter expose the same export.dialog.* ids"
        )
        for (id, fixtureEntry) in fixtureNodes {
            let presenterEntry = try XCTUnwrap(presenterNodes[id], id)
            XCTAssertEqual(fixtureEntry.kind, presenterEntry.kind, "\(id): leaf kind")
            XCTAssertEqual(fixtureEntry.command, presenterEntry.command, "\(id): command")
            XCTAssertEqual(fixtureEntry.enabled, presenterEntry.enabled, "\(id): enabled ref")
        }
        let confirm = try XCTUnwrap(fixtureNodes["export.dialog.confirm"])
        XCTAssertEqual(confirm.enabled, "document.hasObjects")
        let reset = try XCTUnwrap(fixtureNodes["export.dialog.frame.reset"])
        XCTAssertEqual(reset.enabled, "exportFrame.custom")
        let frameNode = try UiNodeValidator.validate(
            try Data(contentsOf: fixtureURL("state-export-frame.json"))
        )
        XCTAssertNoThrow(try UiNodeValidator.validate(frameNode))
        let frameRaw = String(decoding: try DescriptorCodec.encode(frameNode), as: UTF8.self)
        XCTAssertFalse(frameRaw.contains("handle"), "frame guide is host-only, never a descriptor")
        XCTAssertFalse(frameRaw.contains("frame.guide"))
    }

    private struct NodeEntry {
        var kind: LeafKind
        var command: CommandId?
        var enabled: ValueRef?
    }

    private func nodeIndex(_ root: UiNode) -> [StableID: NodeEntry] {
        var result: [StableID: NodeEntry] = [:]
        func visit(_ node: UiNode) {
            switch node.content {
            case .leaf(let leaf):
                result[node.id] = NodeEntry(
                    kind: leaf.kind,
                    command: leaf.command,
                    enabled: leaf.enabled
                )
            case .stack(_, _, let children):
                for child in children { visit(child) }
            case .keyed(let child), .slot(_, let child):
                visit(child)
            case .list(let items, _):
                for item in items { visit(item) }
            case .when(_, let then, let otherwise):
                visit(then)
                if let otherwise { visit(otherwise) }
            case .empty, .pluginPanel:
                break
            }
        }
        visit(root)
        return result
    }

    func testDescriptorGoldensMatchFixtures() throws {
        let goldensDirectory = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("Conformance/descriptor-goldens", isDirectory: true)
        let fixtures = try jsonFiles(in: Self.fixturesDirectory)
            .filter { $0.lastPathComponent.hasPrefix("state-") }
        XCTAssertEqual(fixtures.count, 21)
        for fixture in fixtures {
            let golden = goldensDirectory.appendingPathComponent(fixture.lastPathComponent)
            let fixtureData = try Data(contentsOf: fixture)
            let goldenData = try Data(contentsOf: golden)
            let canonical = try DescriptorCodec.canonical(fixtureData)
            XCTAssertEqual(
                canonical,
                goldenData,
                "\(fixture.lastPathComponent): golden matches the fixture canonically"
            )
            let node = try UiNodeValidator.validate(fixtureData)
            XCTAssertEqual(try DescriptorCodec.decode(goldenData), node)
        }
        let goldenNames = try jsonFiles(in: goldensDirectory).map(\.lastPathComponent)
        XCTAssertEqual(Set(goldenNames), Set(fixtures.map(\.lastPathComponent)))
    }

    func testPlatformMatrixListsM5States() throws {
        let conformance = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("Conformance", isDirectory: true)
        let platform = try XCTUnwrap(
            JSONSerialization.jsonObject(
                with: Data(contentsOf: conformance.appendingPathComponent("platform-matrix.json"))
            ) as? [String: Any]
        )
        let platformStates = try XCTUnwrap(platform["states"] as? [String])
        XCTAssertEqual(platformStates.count, 21)
        for state in ["state-export-frame", "state-restyle", "state-import-error"] {
            XCTAssertTrue(platformStates.contains(state), "platform matrix lists \(state)")
        }
        let snapshot = try XCTUnwrap(
            JSONSerialization.jsonObject(
                with: Data(contentsOf: conformance.appendingPathComponent("snapshot-matrix.json"))
            ) as? [String: Any]
        )
        let snapshotStates = try XCTUnwrap(snapshot["states"] as? [String: Any])
        XCTAssertEqual(snapshotStates.count, 21)
        for state in ["state-export-dialog", "state-export-frame", "state-restyle", "state-import-error"] {
            let entry = try XCTUnwrap(snapshotStates[state], state)
            let entryData = try ConformanceRepo.canonical(object: entry)
            let fixtureData = try Data(
                contentsOf: Self.fixturesDirectory.appendingPathComponent("\(state).json")
            )
            XCTAssertEqual(entryData, try DescriptorCodec.canonical(fixtureData), state)
        }
        let matrixURL = conformance.appendingPathComponent("platform-matrix.json")
        let text = try String(contentsOf: matrixURL, encoding: .utf8)
        XCTAssertTrue(text.contains("fastform.ui.platform-matrix/1"))
        XCTAssertFalse(text.contains("plan_m5_numbers_cite_existing_artifacts"))
    }
}
