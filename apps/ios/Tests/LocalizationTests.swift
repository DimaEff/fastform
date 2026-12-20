import XCTest
@testable import FastFormDemo

/// en/ru catalog completeness (`plan/59` Task 21, `design/48 §2.14`).
final class LocalizationTests: XCTestCase {
    private static let i18nFieldNames: Set<String> = [
        "label_key", "hint_key", "text_key", "alt_key", "reason_key",
        "detail_key", "title_key",
    ]

    private func collectKeys(from value: Any, into keys: inout Set<String>) {
        if let object = value as? [String: Any] {
            for (key, child) in object {
                if Self.i18nFieldNames.contains(key), let string = child as? String {
                    keys.insert(string)
                }
                collectKeys(from: child, into: &keys)
            }
        } else if let array = value as? [Any] {
            for item in array {
                collectKeys(from: item, into: &keys)
            }
        }
    }

    private func sourceKeys(in path: URL) throws -> [String] {
        let text = try String(contentsOf: path, encoding: .utf8)
        let regex = try NSRegularExpression(
            pattern: #""([a-z][a-z0-9_.-]*)"\s*:"#,
            options: []
        )
        let range = NSRange(text.startIndex..., in: text)
        return regex.matches(in: text, range: range).compactMap { match in
            guard let keyRange = Range(match.range(at: 1), in: text) else { return nil }
            return String(text[keyRange])
        }
    }

    func testLocalizationEnRuKeysComplete() throws {
        let english = Strings.en
        let russian = Strings.ru
        XCTAssertFalse(english.isEmpty)
        XCTAssertEqual(Set(english.keys), Set(russian.keys), "en/ru catalogs are symmetric")
        for key in english.keys {
            let en = try XCTUnwrap(english[key])
            let ru = try XCTUnwrap(russian[key])
            XCTAssertFalse(en.isEmpty, "empty en value for \(key)")
            XCTAssertFalse(ru.isEmpty, "empty ru value for \(key)")
            XCTAssertNotEqual(en, key, "en value must not fall back to the key: \(key)")
            XCTAssertNotEqual(ru, key, "ru value must not fall back to the key: \(key)")
        }

        // No duplicate literal keys in either catalog source; each catalog
        // entry appears exactly once.
        for (name, path) in [
            ("en", conformanceRoot.appendingPathComponent("apps/ios/Sources/Shared/Localization/Strings.en.swift")),
            ("ru", conformanceRoot.appendingPathComponent("apps/ios/Sources/Shared/Localization/Strings.ru.swift")),
        ] {
            let literalKeys = try sourceKeys(in: path)
            XCTAssertEqual(
                literalKeys.count,
                Set(literalKeys).count,
                "\(name): duplicate localization key literal"
            )
            XCTAssertEqual(
                Set(literalKeys),
                Set(english.keys),
                "\(name): source literals match the catalog"
            )
        }

        // Every key referenced by any shared fixture field is present in both
        // catalogs (missing keys would render raw tokens on screen).
        var fixtureKeys: Set<String> = []
        let files = try ConformanceRepo.jsonFiles(in: ConformanceRepo.fixturesDirectory)
        XCTAssertGreaterThanOrEqual(files.count, 18)
        for url in files {
            let data = try Data(contentsOf: url)
            let object = try JSONSerialization.jsonObject(with: data)
            collectKeys(from: object, into: &fixtureKeys)
        }
        let invalidFiles = try ConformanceRepo.jsonFiles(
            in: ConformanceRepo.fixturesDirectory.appendingPathComponent("invalid", isDirectory: true)
        )
        for url in invalidFiles {
            let data = try Data(contentsOf: url)
            let object = try JSONSerialization.jsonObject(with: data)
            collectKeys(from: object, into: &fixtureKeys)
        }
        XCTAssertGreaterThan(fixtureKeys.count, 20)
        for key in fixtureKeys.sorted() {
            XCTAssertNotNil(english[key], "missing en fixture key \(key)")
            XCTAssertNotNil(russian[key], "missing ru fixture key \(key)")
        }

        // Runtime constants introduced by the a11y/conformance surfaces.
        let required: [I18nKey] = [
            "canvas.title",
            "canvas.object.selected",
            "document.save",
            "placeholder.unknown_kind",
            "placeholder.plugin_panel_outside_slot",
            "placeholder.plugin_panel_zone_mismatch",
            "placeholder.canvas_preview_out_of_scope",
            "panel.missing_brush",
            "panel.revoked",
            "panel.error",
            "panel.unknown_kind",
        ] + RecoveryPresenter.localizationKeys
        for key in required {
            XCTAssertNotNil(english[key], "missing en runtime key \(key)")
            XCTAssertNotNil(russian[key], "missing ru runtime key \(key)")
        }
    }
}
