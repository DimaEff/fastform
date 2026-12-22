import XCTest
@testable import FastFormDemo

/// Contract-level tests for `UiNode` identity, closed per-kind fields and the
/// closed `CommandId`/`PredicateId` registries (plan/59 Task 9).
final class UiNodeTests: XCTestCase {
    private func decodeNode(_ json: String) throws -> UiNode {
        try DescriptorCodec.decode(Data(json.utf8))
    }

    private func nodeJSON(leaf: String) -> String {
        """
        {"id":"node","slot":"toolbar.trailing","content":{"type":"leaf","leaf":\(leaf)}}
        """
    }

    /// Collects every JSON value stored under an `id` key, in document order.
    private func collectIDs(_ value: Any) -> [String] {
        var ids: [String] = []
        if let object = value as? [String: Any] {
            if let id = object["id"] as? String {
                ids.append(id)
            }
            for key in object.keys.sorted() {
                ids.append(contentsOf: collectIDs(object[key] as Any))
            }
        } else if let array = value as? [Any] {
            for item in array {
                ids.append(contentsOf: collectIDs(item))
            }
        }
        return ids
    }

    func testUiNodeHasSingleIdentity() throws {
        func makeRoot(childID: String, slot: SlotId = .toolbarTrailing) -> UiNode {
            let button = Leaf(
                kind: .button,
                fields: .button(labelKey: "tool.brush", iconId: nil, role: .normal),
                style: StyleRef(),
                command: .toolBrush
            )
            let child = UiNode(id: childID, slot: slot, content: .leaf(button))
            return UiNode(
                id: "toolbar",
                slot: .toolbar,
                content: .stack(axis: .horizontal, gap: .space2, children: [child])
            )
        }

        let before = makeRoot(childID: "toolbar.brush")
        let after = makeRoot(childID: "toolbar.brush.renamed")

        let beforeJSON = try JSONSerialization.jsonObject(with: DescriptorCodec.encode(before))
        let afterJSON = try JSONSerialization.jsonObject(with: DescriptorCodec.encode(after))
        let beforeIDs = collectIDs(beforeJSON)
        let afterIDs = collectIDs(afterJSON)

        XCTAssertEqual(beforeIDs.count, 2, "only UiNode.id contributes identities")
        XCTAssertEqual(afterIDs.count, 2, "child mutation keeps the identity count")
        XCTAssertEqual(Set(beforeIDs).count, beforeIDs.count, "no duplicate ids")
        XCTAssertEqual(Set(afterIDs).count, afterIDs.count, "no duplicate ids after mutation")
        XCTAssertEqual(Set(beforeIDs).symmetricDifference(Set(afterIDs)),
                       ["toolbar.brush", "toolbar.brush.renamed"],
                       "mutating a child id changes exactly one node identity")

        let encoded = try DescriptorCodec.encode(before)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        let content = try XCTUnwrap(object["content"] as? [String: Any])
        XCTAssertEqual(Set(content.keys), ["type", "axis", "gap", "children"],
                       "SlotContent variants carry no second id")
        let childObject = try XCTUnwrap((content["children"] as? [[String: Any]])?.first)
        XCTAssertEqual(childObject["id"] as? String, "toolbar.brush")

        let duplicateRoot = makeRoot(childID: "toolbar")
        XCTAssertThrowsError(try UiNodeValidator.validate(duplicateRoot),
                             "duplicate UiNode ids are rejected")
        XCTAssertNoThrow(try UiNodeValidator.validate(before))
    }

    func testLeafFieldsAreClosedPerKind() throws {
        let button = try decodeNode(nodeJSON(leaf: """
        {"kind":"button","fields":{"label_key":"tool.brush"},"style":{}}
        """))
        guard case .leaf(let leaf) = button.content,
              case .button(let labelKey, _, _) = leaf.fields else {
            return XCTFail("button fields decoded as the wrong case")
        }
        XCTAssertEqual(labelKey, "tool.brush")

        // A button field from another kind is rejected.
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"button","fields":{"label_key":"tool.brush","value_ref":"tool.active"},"style":{}}
        """)))
        // A slider field from another kind is rejected.
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"slider","fields":{"text_key":"tool.brush","value_ref":"tool.size","min":1,"max":10,"step":1},"style":{}}
        """)))
        // A missing required field is rejected.
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"toggle","fields":{"label_key":"tool.finger"},"style":{}}
        """)))
        // A generic dictionary key is rejected.
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"text","fields":{"text_key":"tool.brush","payload_dictionary":{"a":1}},"style":{}}
        """)))
        // Fields from another kind cannot smuggle in shape.
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"text","fields":{"label_key":"tool.brush"},"style":{}}
        """)))
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"button","fields":{"label_key":"tool.brush"},"style":{},"closure":"() -> Void"}
        """)))

        // color-swatch uses a color token, never a hex literal.
        let swatch = try decodeNode(nodeJSON(leaf: """
        {"kind":"color-swatch","fields":{"value_ref":"panel.brush.color"},"style":{"color":"color.accent"}}
        """))
        guard case .leaf(let swatchLeaf) = swatch.content,
              case .colorSwatch(_, let valueRef) = swatchLeaf.fields else {
            return XCTFail("color-swatch failed to decode")
        }
        XCTAssertEqual(valueRef, "panel.brush.color")
        XCTAssertEqual(swatchLeaf.style.color, .colorAccent)
        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"color-swatch","fields":{"value_ref":"panel.brush.color"},"style":{"color":"#FF0000"}}
        """)))
        XCTAssertNil(ColorToken(rawValue: "#FF0000"))
    }

    func testCommandAndPredicateRegistriesRejectUnknown() throws {
        XCTAssertEqual(CommandId.allCases.count, 48)
        XCTAssertEqual(Set(CommandId.allCases.map(\.rawValue)).count, 48)
        XCTAssertEqual(CommandId(rawValue: "export.frame.edit"), .exportFrameEdit)
        XCTAssertEqual(CommandId(rawValue: "export.frame.reset"), .exportFrameReset)
        XCTAssertEqual(PredicateId.allCases.count, 13)
        XCTAssertEqual(Set(PredicateId.allCases.map(\.rawValue)).count, 13)

        XCTAssertNil(CommandId(rawValue: "edit.explode"))
        XCTAssertNil(CommandId(rawValue: "tool.paint"))
        XCTAssertNil(PredicateId(rawValue: "selection.empty"))
        XCTAssertNil(PredicateId(rawValue: "tool == brush"))

        XCTAssertEqual(CommandId(rawValue: "edit.undo"), .editUndo)
        XCTAssertEqual(PredicateId(rawValue: "history.can_undo"), .historyCanUndo)
        XCTAssertEqual(CommandId.plugin("com.example.x.run").rawValue, "plugin.com.example.x.run")
        XCTAssertEqual(CommandId(rawValue: "plugin.com.example.x.run"), .plugin("com.example.x.run"))
        XCTAssertFalse(CommandId.plugin("com.example.x.run").isBuiltIn)

        XCTAssertThrowsError(try decodeNode(nodeJSON(leaf: """
        {"kind":"button","fields":{"label_key":"tool.brush"},"style":{},"command":"edit.explode"}
        """)))
        XCTAssertThrowsError(try DescriptorCodec.decode(Data("""
        {"id":"root","slot":"toolbar.trailing","content":{"type":"when","predicate":"selection.empty","then":{"id":"child","slot":"toolbar.trailing","content":{"type":"empty"}}}}
        """.utf8)))
        XCTAssertThrowsError(try DescriptorCodec.decode(Data("""
        {"id":"root","slot":"toolbar.trailing","content":{"type":"leaf","leaf":{"kind":"button","fields":{"label_key":"tool.brush"},"style":{},"command":"plugin.com.example.x.run"}}}
        """.utf8)), "descriptor commands are closed host ids")
    }

    func testLayoutAndThemeAreNotPredicates() throws {
        for id in PredicateId.allCases {
            XCTAssertFalse(id.rawValue.hasPrefix("layout."), id.rawValue)
            XCTAssertFalse(id.rawValue.hasPrefix("theme."), id.rawValue)
        }
        XCTAssertNil(PredicateId(rawValue: "layout.compact"))
        XCTAssertNil(PredicateId(rawValue: "theme.dark"))
        XCTAssertNil(PredicateId(rawValue: "presentation.compact"))
        XCTAssertThrowsError(try DescriptorCodec.decode(Data("""
        {"id":"root","slot":"toolbar.trailing","content":{"type":"when","predicate":"layout.compact","then":{"id":"child","slot":"toolbar.trailing","content":{"type":"empty"}}}}
        """.utf8)))
        XCTAssertThrowsError(try DescriptorCodec.decode(Data("""
        {"id":"root","slot":"toolbar.trailing","content":{"type":"when","predicate":"theme.dark","then":{"id":"child","slot":"toolbar.trailing","content":{"type":"empty"}}}}
        """.utf8)))

        let node = UiNode(
            id: "root",
            slot: .toolbar,
            content: .stack(axis: .horizontal, gap: .space2, children: [])
        )
        let encoded = String(decoding: try DescriptorCodec.encode(node), as: UTF8.self)
        XCTAssertFalse(encoded.contains("layout."))
        XCTAssertFalse(encoded.contains("theme."))
    }
}
