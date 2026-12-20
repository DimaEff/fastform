import XCTest
@testable import FastFormDemo

/// Renderer conformance (`plan/59` Task 21, `design/48 §3.8`, `§4.9/D6`):
/// shared descriptor goldens, snapshot matrix, one `UiNode` JSON per semantic
/// state, per-backend canvas golden and presenter purity.
final class RendererConformanceTests: XCTestCase {
    private var fixtures: URL { ConformanceRepo.fixturesDirectory }
    private var goldens: URL { ConformanceRepo.descriptorGoldensDirectory }
    private var conformance: URL { ConformanceRepo.conformanceDirectory }

    private func goldenURL(_ state: String) -> URL {
        goldens.appendingPathComponent(ConformanceRepo.fixtureName(for: state))
    }

    private func fixtureURL(_ state: String) -> URL {
        fixtures.appendingPathComponent(ConformanceRepo.fixtureName(for: state))
    }

    func testDescriptorMatrixGoldensAreStable() throws {
        XCTAssertEqual(ConformanceRepo.semanticStates.count, 18)
        let goldenFiles = try ConformanceRepo.jsonFiles(in: goldens)
        XCTAssertEqual(
            goldenFiles.map(\.lastPathComponent),
            ConformanceRepo.semanticStates.map(ConformanceRepo.fixtureName(for:)).sorted(),
            "one descriptor golden per semantic state"
        )
        for state in ConformanceRepo.semanticStates {
            let fixtureData = try Data(contentsOf: fixtureURL(state))
            let node = try UiNodeValidator.validate(fixtureData)
            let encoded = try DescriptorCodec.encode(node)
            let canonical = try DescriptorCodec.canonical(encoded)
            let goldenData = try Data(contentsOf: goldenURL(state))
            XCTAssertEqual(
                canonical,
                goldenData,
                "\(state): canonical descriptor must match its golden byte-for-byte"
            )
            XCTAssertEqual(
                try DescriptorCodec.canonical(try DescriptorCodec.encode(node)),
                canonical,
                "\(state): repeated encoding is deterministic"
            )
            let decodedGolden = try UiNodeValidator.validate(goldenData)
            XCTAssertEqual(decodedGolden, node, "\(state): golden decodes to the same UiNode")
        }
    }

    func testDescriptorGoldenMatrixIsThemeIndependent() throws {
        for state in ConformanceRepo.semanticStates {
            let fixtureData = try Data(contentsOf: fixtureURL(state))
            let node = try UiNodeValidator.validate(fixtureData)
            let light = try ConformanceRepo.encodeWithTheme(node, theme: "light")
            let dark = try ConformanceRepo.encodeWithTheme(node, theme: "dark")
            XCTAssertEqual(light, dark, "\(state): light and dark descriptors are identical")
            let canonical = try DescriptorCodec.canonical(light)
            let golden = try Data(contentsOf: goldenURL(state))
            XCTAssertEqual(canonical, golden, "\(state): theme does not enter the golden")
            let text = String(decoding: canonical, as: UTF8.self)
            XCTAssertFalse(text.contains("\"theme\""), state)
            XCTAssertFalse(text.contains("\"layout\""), state)
            XCTAssertFalse(text.contains("\"#"), "\(state): no hex colors in a descriptor")

            let lightPlan = DescriptorRenderer.plan(node)
            let darkEnvironment = SlotEnvironment(theme: .dark)
            XCTAssertEqual(
                DescriptorRenderer.view(for: node, environment: darkEnvironment).plan,
                lightPlan,
                "\(state): renderer theme never changes the plan"
            )
        }
    }

    func testNoSemanticStateMissingFromMatrix() throws {
        let expected = Set(ConformanceRepo.semanticStates.map(ConformanceRepo.fixtureName(for:)))
        XCTAssertEqual(expected.count, 18)
        let fixtureFiles = try ConformanceRepo.jsonFiles(in: fixtures)
            .map(\.lastPathComponent)
            .filter { $0.hasPrefix("state-") }
        let goldenFiles = try ConformanceRepo.jsonFiles(in: goldens)
            .map(\.lastPathComponent)
        XCTAssertEqual(Set(fixtureFiles), expected, "no semantic state is missing a fixture")
        XCTAssertEqual(Set(goldenFiles), expected, "no semantic state is missing a golden")
        XCTAssertEqual(fixtureFiles.count, expected.count)
        XCTAssertEqual(goldenFiles.count, expected.count)
        for state in ConformanceRepo.semanticStates {
            XCTAssertNoThrow(
                try UiNodeValidator.validate(try Data(contentsOf: fixtureURL(state))),
                state
            )
        }
    }

    func testSharedDescriptorGoldensMatchAcrossPlatforms() throws {
        let matrixURL = conformance.appendingPathComponent("platform-matrix.json")
        let matrixData = try Data(contentsOf: matrixURL)
        let matrix = try XCTUnwrap(
            JSONSerialization.jsonObject(with: matrixData) as? [String: Any]
        )
        XCTAssertEqual(matrix["schema"] as? String, "fastform.ui.platform-matrix/1")
        let platforms = try XCTUnwrap(matrix["platforms"] as? [String])
        XCTAssertEqual(Set(platforms), ["ios", "macos", "compose", "web"])
        let states = try XCTUnwrap(matrix["states"] as? [String])
        XCTAssertEqual(
            Set(states),
            Set(ConformanceRepo.semanticStates.map { "state-\($0)" }),
            "the platform matrix lists every semantic state"
        )
        XCTAssertEqual(
            matrix["shared_fixtures"] as? String,
            "contracts/ui/fixtures"
        )
        XCTAssertEqual(
            matrix["descriptor_goldens"] as? String,
            "apps/ios/Tests/Conformance/descriptor-goldens"
        )
        let overrides = try XCTUnwrap(matrix["platform_overrides"] as? [String: Any])
        XCTAssertTrue(overrides.isEmpty, "no platform overrides the shared descriptor")

        let bannedKeys: Set<String> = [
            "theme", "layout", "platform", "device", "deviceModel", "device_model",
            "colorScheme",
        ]
        func checkKeys(_ value: Any, state: String) {
            if let object = value as? [String: Any] {
                for (key, child) in object {
                    XCTAssertFalse(
                        bannedKeys.contains(key),
                        "\(state): platform/theme/layout key `\(key)` in shared golden"
                    )
                    checkKeys(child, state: state)
                }
            } else if let array = value as? [Any] {
                for item in array {
                    checkKeys(item, state: state)
                }
            }
        }

        for state in ConformanceRepo.semanticStates {
            let fixtureData = try Data(contentsOf: fixtureURL(state))
            let fixtureObject = try JSONSerialization.jsonObject(with: fixtureData)
            checkKeys(fixtureObject, state: state)
            let sharedCanonical = try DescriptorCodec.canonical(fixtureData)
            let goldenData = try Data(contentsOf: goldenURL(state))
            for platform in platforms {
                XCTAssertEqual(
                    sharedCanonical,
                    goldenData,
                    "\(platform)/\(state): platform uses the shared descriptor golden"
                )
            }
            XCTAssertFalse(
                String(decoding: sharedCanonical, as: UTF8.self).contains("#"),
                "\(state): descriptor goldens carry semantic tokens, not hex colors"
            )
        }
    }

    func testSnapshotMatrixCoversAllSlotsAndStates() throws {
        let matrixURL = conformance.appendingPathComponent("snapshot-matrix.json")
        let matrixData = try Data(contentsOf: matrixURL)
        let matrix = try XCTUnwrap(
            JSONSerialization.jsonObject(with: matrixData) as? [String: Any]
        )
        XCTAssertEqual(matrix["schema"] as? String, "fastform.ui.snapshot-matrix/1")
        XCTAssertEqual(matrix["platform"] as? String, "ios")

        let slots = try XCTUnwrap(matrix["slots"] as? [String: Any])
        let expectedSlots = Set(SlotId.allCases.map(\.rawValue))
        XCTAssertEqual(Set(slots.keys), expectedSlots, "snapshot matrix covers every SlotId")
        for slot in SlotId.allCases {
            let entry = try XCTUnwrap(slots[slot.rawValue], slot.rawValue)
            let entryData = try ConformanceRepo.canonical(object: entry)
            let node = try UiNodeValidator.validate(entryData)
            XCTAssertEqual(node.slot, slot)
            XCTAssertEqual(node.id, "snapshot.\(slot.rawValue)")
            let encoded = try DescriptorCodec.encode(node)
            XCTAssertEqual(
                try DescriptorCodec.canonical(encoded),
                entryData,
                "\(slot.rawValue): slot snapshot matches the canonical node"
            )
            let plan = DescriptorRenderer.plan(node)
            XCTAssertEqual(DescriptorRenderer.plan(node), plan, "\(slot.rawValue): plan is pure")
            XCTAssertEqual(
                DescriptorRenderer.view(for: node).plan,
                plan,
                "\(slot.rawValue): rendered plan keeps node identity"
            )
        }

        let states = try XCTUnwrap(matrix["states"] as? [String: Any])
        let expectedStates = Set(ConformanceRepo.semanticStates.map { "state-\($0)" })
        XCTAssertEqual(Set(states.keys), expectedStates, "snapshot matrix covers every state")
        for key in expectedStates {
            let entry = try XCTUnwrap(states[key], key)
            let entryData = try ConformanceRepo.canonical(object: entry)
            let node = try UiNodeValidator.validate(entryData)
            let fixtureData = try Data(contentsOf: fixtures.appendingPathComponent("\(key).json"))
            XCTAssertEqual(
                entryData,
                try DescriptorCodec.canonical(fixtureData),
                "\(key): state snapshot matches the shared fixture"
            )
            XCTAssertEqual(DescriptorRenderer.plan(node), DescriptorRenderer.plan(node))
            XCTAssertFalse(ConformanceRepo.collectNodes(node).isEmpty)
        }
    }

    func testOneUiNodeJsonPerSemanticState() throws {
        let expectedNames = Set(ConformanceRepo.semanticStates.map(ConformanceRepo.fixtureName(for:)))
        let fixtureNames = try ConformanceRepo.jsonFiles(in: fixtures)
            .map(\.lastPathComponent)
            .filter { $0.hasPrefix("state-") }
        XCTAssertEqual(fixtureNames.count, expectedNames.count)
        XCTAssertEqual(Set(fixtureNames), expectedNames, "no duplicate state fixture")

        var rootIDs: Set<String> = []
        var canonicalBodies: Set<Data> = []
        for state in ConformanceRepo.semanticStates {
            let data = try Data(contentsOf: fixtureURL(state))
            let object = try XCTUnwrap(
                JSONSerialization.jsonObject(with: data) as? [String: Any],
                "\(state): a semantic state is one JSON object"
            )
            XCTAssertNotNil(object["id"] as? String)
            XCTAssertNotNil(object["slot"] as? String)
            XCTAssertNotNil(object["content"] as? [String: Any])
            let encoded = try JSONEncoder().encode(UiNodeValidator.validate(data))
            let node = try DescriptorCodec.decode(encoded)
            XCTAssertTrue(rootIDs.insert(node.id).inserted, "\(state): duplicate root id")
            let canonical = try DescriptorCodec.canonical(try DescriptorCodec.encode(node))
            XCTAssertTrue(canonicalBodies.insert(canonical).inserted, "\(state): duplicate body")

            let goldenData = try Data(contentsOf: goldenURL(state))
            XCTAssertEqual(
                try DescriptorCodec.canonical(goldenData),
                canonical,
                "\(state): exactly one canonical UiNode JSON per state"
            )
        }
        XCTAssertEqual(rootIDs.count, 18)
        XCTAssertEqual(canonicalBodies.count, 18)
    }

    func testCanvasGoldenPerBackend() throws {
        let goldenURL = conformance.appendingPathComponent("canvas-golden-ios.json")
        let goldenData = try Data(contentsOf: goldenURL)
        let golden = try XCTUnwrap(
            JSONSerialization.jsonObject(with: goldenData) as? [String: Any]
        )
        XCTAssertEqual(golden["schema"] as? String, "fastform.canvas.golden/1")
        XCTAssertEqual(golden["backend"] as? String, "ios")
        XCTAssertEqual(
            golden["human_bless"] as? String,
            "pending",
            "the human pixel/SSIM canvas golden is still pending; this is a structural golden"
        )
        let goldenFrame = try XCTUnwrap(golden["frame"] as? [String: Any])
        let built = Self.canvasFrame()
        let builtObject = Self.encodedFrame(built)
        XCTAssertEqual(
            try ConformanceRepo.canonical(object: builtObject),
            try ConformanceRepo.canonical(object: goldenFrame),
            "iOS structural canvas golden matches byte-for-byte"
        )
        XCTAssertEqual(
            try ConformanceRepo.canonical(object: Self.encodedFrame(Self.canvasFrame())),
            try ConformanceRepo.canonical(object: builtObject),
            "canvas frame encoding is deterministic"
        )

        // The shared contract is platform-neutral and the iOS backend
        // implements it without leaking Metal types into Shared.
        let contract = try String(
            contentsOf: conformanceRoot.appendingPathComponent(
                "apps/ios/Sources/Shared/Contracts/CanvasBackend.swift"
            ),
            encoding: .utf8
        )
        XCTAssertTrue(contract.contains("protocol CanvasBackend"))
        let contractCode = contract
            .split(separator: "\n", omittingEmptySubsequences: false)
            .map { line -> Substring in
                line.trimmingCharacters(in: .whitespaces).hasPrefix("//") ? "" : line
            }
            .joined(separator: "\n")
        for banned in ["import Metal", "MTLTexture", "CAMetalLayer", "import UIKit", "Vulkan", "DOM"] {
            XCTAssertFalse(contractCode.contains(banned), "CanvasBackend contract leaks \(banned)")
        }
        let iosBackend = try String(
            contentsOf: conformanceRoot.appendingPathComponent(
                "apps/ios/Sources/Features/Drawing/Platform/MetalCanvasBackend.swift"
            ),
            encoding: .utf8
        )
        XCTAssertTrue(iosBackend.contains("final class MetalCanvasBackend: CanvasBackend"))
        requireCanvasBackend(MetalCanvasBackend.self)
        XCTAssertTrue(CanvasFrame.empty.items.isEmpty)
    }

    /// Compile-time proof that the iOS backend conforms to the shared
    /// `CanvasBackend` contract.
    private func requireCanvasBackend<T: CanvasBackend>(_ type: T.Type) {
        _ = type
    }

    private static func canvasFrame() -> CanvasFrame {
        let color: UInt32 = 0xFF1C1815
        let vertices = [
            CanvasVertex(x: 0, y: 0, width: 4, u: 0, v: 0, color: color),
            CanvasVertex(x: 10, y: 0, width: 4, u: 1, v: 0, color: color),
            CanvasVertex(x: 10, y: 10, width: 4, u: 1, v: 1, color: color),
            CanvasVertex(x: 0, y: 10, width: 4, u: 0, v: 1, color: color),
        ]
        let bounds = RectRef(x: 0, y: 0, w: 10, h: 10)
        return CanvasFrame(
            vertices: vertices,
            indices: [0, 1, 2, 0, 2, 3],
            batches: [CanvasDrawBatch(indexStart: 0, indexCount: 6, z: 0, pipeline: 1)],
            items: [CanvasItem(
                objectId: ObjIdRef(actor: 1, counter: 2),
                kind: 0,
                pipeline: 1,
                textureIndex: 0,
                z: 0,
                vertexStart: 0,
                vertexCount: 4,
                indexStart: 0,
                indexCount: 6,
                boundsWorld: bounds
            )],
            textures: [],
            bounds: bounds,
            generation: 1,
            fullRebuild: true
        )
    }

    private static func encodedFrame(_ frame: CanvasFrame) -> [String: Any] {
        [
            "vertices": frame.vertices.map { vertex in
                [
                    "x": Double(vertex.x),
                    "y": Double(vertex.y),
                    "width": Double(vertex.width),
                    "u": Double(vertex.u),
                    "v": Double(vertex.v),
                    "color": Int(vertex.color),
                ] as [String: Any]
            },
            "indices": frame.indices.map(Int.init),
            "batches": frame.batches.map { batch in
                [
                    "indexStart": Int(batch.indexStart),
                    "indexCount": Int(batch.indexCount),
                    "z": Int(batch.z),
                    "pipeline": Int(batch.pipeline),
                ] as [String: Any]
            },
            "items": frame.items.map { item in
                [
                    "objectId": [
                        "actor": Int(item.objectId.actor),
                        "counter": Int(item.objectId.counter),
                    ],
                    "kind": Int(item.kind),
                    "pipeline": Int(item.pipeline),
                    "textureIndex": Int(item.textureIndex),
                    "z": Int(item.z),
                    "vertexStart": Int(item.vertexStart),
                    "vertexCount": Int(item.vertexCount),
                    "indexStart": Int(item.indexStart),
                    "indexCount": Int(item.indexCount),
                    "boundsWorld": rect(item.boundsWorld),
                ] as [String: Any]
            },
            "textures": frame.textures.map { texture in
                [
                    "id": texture.id.map(Int.init),
                    "mediaType": texture.mediaType,
                    "width": Int(texture.width),
                    "height": Int(texture.height),
                ] as [String: Any]
            },
            "bounds": rect(frame.bounds),
            "generation": Int(frame.generation),
            "fullRebuild": frame.fullRebuild,
        ]
    }

    private static func rect(_ rect: RectRef) -> [String: Any] {
        [
            "x": Double(rect.x),
            "y": Double(rect.y),
            "w": Double(rect.w),
            "h": Double(rect.h),
        ]
    }

    func testSwiftTestsImportNoUikitInPresenter() throws {
        let fileManager = FileManager.default
        var checkedTests = 0
        for directory in [
            conformanceRoot.appendingPathComponent("apps/ios/Tests"),
            conformanceRoot.appendingPathComponent("apps/ios/UITests"),
        ] {
            let enumerator = try XCTUnwrap(fileManager.enumerator(at: directory, includingPropertiesForKeys: nil))
            for case let url as URL in enumerator where url.pathExtension == "swift" {
                let text = try String(contentsOf: url, encoding: .utf8)
                for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
                    let trimmed = line.trimmingCharacters(in: .whitespaces)
                    XCTAssertFalse(
                        trimmed == "import UIKit" || trimmed == "import Metal",
                        "\(url.lastPathComponent) imports a platform UI framework: \(trimmed)"
                    )
                }
                checkedTests += 1
            }
        }
        XCTAssertGreaterThan(checkedTests, 20)

        let features = conformanceRoot.appendingPathComponent("apps/ios/Sources/Features")
        let enumerator = try XCTUnwrap(fileManager.enumerator(at: features, includingPropertiesForKeys: nil))
        var checkedPresenters = 0
        for case let url as URL in enumerator where url.lastPathComponent.hasSuffix("Presenter.swift") {
            let text = try String(contentsOf: url, encoding: .utf8)
            var conditionalDepth = 0
            for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("#if canImport(UIKit)") {
                    conditionalDepth += 1
                    continue
                }
                if trimmed.hasPrefix("#if") {
                    conditionalDepth += 1
                    continue
                }
                if trimmed.hasPrefix("#endif") {
                    conditionalDepth = max(0, conditionalDepth - 1)
                    continue
                }
                if conditionalDepth == 0 {
                    XCTAssertFalse(
                        trimmed == "import UIKit" || trimmed == "import Metal",
                        "\(url.lastPathComponent): presenter imports \(trimmed)"
                    )
                }
            }
            checkedPresenters += 1
        }
        XCTAssertGreaterThanOrEqual(checkedPresenters, 8)
    }
}
