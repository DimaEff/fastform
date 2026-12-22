import Foundation
import XCTest
@testable import FastFormDemo

/// Shared paths and helpers for the Task 21 conformance suite.
enum ConformanceRepo {
    static let root: URL = {
        if let configured = ProcessInfo.processInfo.environment["FASTFORM_REPO_ROOT"] {
            return URL(fileURLWithPath: configured, isDirectory: true)
        }
        return URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repository root
    }()

    static var fixturesDirectory: URL {
        root.appendingPathComponent("contracts/ui/fixtures", isDirectory: true)
    }

    static var conformanceDirectory: URL {
        root.appendingPathComponent("apps/ios/Tests/Conformance", isDirectory: true)
    }

    static var descriptorGoldensDirectory: URL {
        conformanceDirectory.appendingPathComponent("descriptor-goldens", isDirectory: true)
    }

    static let semanticStates: [String] = [
        "empty",
        "drawing",
        "tool-selected",
        "selection-nonempty",
        "embedded-selected",
        "plugin-panel-tool-options",
        "plugin-error",
        "unknown-panel-kind",
        "unavailable-object",
        "provider-missing",
        "saving",
        "save-error",
        "recovery",
        "presence-stub",
        "library-empty",
        "library-populated",
        "export-dialog",
        "confirm-dialog",
        "export-frame",
        "restyle",
        "import-error",
    ]

    static func fixtureName(for state: String) -> String {
        "state-\(state).json"
    }

    static func jsonFiles(in directory: URL) throws -> [URL] {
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

    static func canonical(_ data: Data) throws -> Data {
        let object = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        return try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    }

    static func canonical(object: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    }

    static func encodeWithTheme(_ node: UiNode, theme: String) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        encoder.userInfo[CodingUserInfoKey(rawValue: "fastform.test.theme")!] = theme
        return try encoder.encode(node)
    }

    static func collectNodes(_ node: UiNode) -> [UiNode] {
        var result = [node]
        switch node.content {
        case .empty, .leaf, .pluginPanel:
            break
        case .stack(_, _, let children):
            for child in children {
                result.append(contentsOf: collectNodes(child))
            }
        case .keyed(let child):
            result.append(contentsOf: collectNodes(child))
        case .list(let items, _):
            for item in items {
                result.append(contentsOf: collectNodes(item))
            }
        case .when(_, let then, let otherwise):
            result.append(contentsOf: collectNodes(then))
            if let otherwise {
                result.append(contentsOf: collectNodes(otherwise))
            }
        case .slot(_, let child):
            result.append(contentsOf: collectNodes(child))
        }
        return result
    }
}

extension XCTestCase {
    /// Repository root used by the conformance tests.
    var conformanceRoot: URL { ConformanceRepo.root }
}
