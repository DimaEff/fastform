import Foundation
import XCTest
@testable import FastFormDemo

/// Inline I/O for the empty-state integration tests.
private final class InlineEmptyStateIO: DocumentIOExecutor {
    func execute(
        _ work: @escaping () throws -> Void,
        completion: @escaping (Result<Void, Error>) -> Void
    ) {
        do {
            try work()
            completion(.success(()))
        } catch {
            completion(.failure(error))
        }
    }

    func executeAndWait<T>(_ work: @escaping () throws -> T) throws -> T {
        try work()
    }
}

/// Scheduler that actually fires stored debounce work on `advance`.
private final class FiringEmptyStateScheduler: DocumentScheduling {
    private final class Token: DocumentCancelToken {
        var isCancelled = false
        func cancel() { isCancelled = true }
    }

    private struct Pending {
        let due: TimeInterval
        let work: () -> Void
        let token: Token
    }

    private var current: TimeInterval = 0
    private var pending: [Pending] = []
    private(set) var firedCount = 0

    var now: TimeInterval { current }

    func schedule(
        after delay: TimeInterval,
        _ work: @escaping () -> Void
    ) -> DocumentCancelToken {
        let token = Token()
        pending.append(Pending(due: current + delay, work: work, token: token))
        return token
    }

    func advance(by delta: TimeInterval) {
        let target = current + delta
        while true {
            let due = pending.filter { !$0.token.isCancelled && $0.due <= target + 1e-9 }
            guard let next = due.min(by: { $0.due < $1.due }) else { break }
            pending.removeAll { $0.token === next.token }
            current = next.due
            firedCount += 1
            next.work()
        }
        current = target
    }
}

/// First-stroke creation, empty-state nodes, onboarding persistence and the
/// en/ru catalogs (`plan/59` Task 18, `design/48 §2.2`, `§2.6`, `§2.14`).
final class EmptyStateTests: XCTestCase {
    private func makeRoot() throws -> URL {
        let root = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("ff-empty-state-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock {
            try? FileManager.default.removeItem(at: root)
        }
        return root
    }

    private func addStroke(to bridge: FastForm, seed: UInt64 = 7) throws {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        var first = FfSample()
        first.x = 10
        first.y = 10
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = 40
        second.y = 10
        second.pressure = 0.5
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func collectNodes(_ node: UiNode) -> [UiNode] {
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

    func testFirstStrokeCreatesDocument() throws {
        let root = try makeRoot()
        let scheduler = FiringEmptyStateScheduler()
        let library = LibraryPresenter(
            root: root,
            io: InlineEmptyStateIO(),
            scheduler: scheduler
        )
        let defaults = UserDefaults(suiteName: "empty.first-stroke.\(UUID().uuidString)")!
        let opened = try library.newDocument()
        let canvas = CanvasPresenter(bridge: opened.bridge, cameraStore: defaults)
        canvas.attach(documentSession: opened.session)

        XCTAssertEqual(opened.bridge.objectCount, 0)
        XCTAssertEqual(opened.bridge.generation, 0)
        XCTAssertTrue(canvas.documentEmpty)
        let emptyNodes = EmptyStatePresenter.present(
            documentEmpty: canvas.documentEmpty,
            recent: library.recent,
            hints: OnboardingHint.allCases,
            target: .simulator
        )
        XCTAssertFalse(emptyNodes.isEmpty)
        for node in emptyNodes {
            XCTAssertNoThrow(try UiNodeValidator.validate(node))
        }
        let documentURL = opened.meta.documentFileURL(in: root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: documentURL.path))

        // The first stroke creates the first object and the document; the
        // file lands after the first autosave.
        try addStroke(to: opened.bridge)
        canvas.documentDidMutate()
        XCTAssertEqual(opened.bridge.objectCount, 1, "the first stroke creates the first object")
        XCTAssertGreaterThan(opened.bridge.generation, 0)
        XCTAssertGreaterThan(opened.bridge.documentID.count, 0, "the document exists")
        XCTAssertFalse(canvas.documentEmpty)
        XCTAssertEqual(opened.session.meta.generation, opened.bridge.generation)
        XCTAssertEqual(opened.session.state, .dirty)
        XCTAssertTrue(EmptyStatePresenter.present(
            documentEmpty: canvas.documentEmpty,
            recent: library.recent,
            hints: OnboardingHint.allCases,
            target: .simulator
        ).isEmpty)

        scheduler.advance(by: 2.0)
        XCTAssertEqual(scheduler.firedCount, 1)
        XCTAssertEqual(opened.session.state, .clean)
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: documentURL.path),
            "the document file is created by the first autosave"
        )
        library.reload()
        XCTAssertEqual(library.items.map(\.id), [opened.meta.id])
        XCTAssertEqual(library.recent.map(\.id), [opened.meta.id])
    }

    func testEmptyStateFirstStrokeCreatesObject() throws {
        let bridge = try FastForm(actor: 1)
        let defaults = UserDefaults(suiteName: "empty.state.\(UUID().uuidString)")!
        let canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults)
        XCTAssertTrue(canvas.documentEmpty)

        let nodes = EmptyStatePresenter.present(
            documentEmpty: canvas.documentEmpty,
            recent: [],
            hints: OnboardingHint.allCases,
            target: .pad
        )
        for node in nodes {
            XCTAssertNoThrow(try UiNodeValidator.validate(node))
        }
        let all = nodes.flatMap(collectNodes)
        XCTAssertTrue(all.contains { $0.id == "empty.root" })
        let start = try XCTUnwrap(all.first { $0.id == "empty.start" })
        guard case .leaf(let startLeaf) = start.content,
              case .button(let labelKey, _, let role) = startLeaf.fields else {
            return XCTFail("Start drawing is a primary button")
        }
        XCTAssertEqual(labelKey, "empty.start_drawing")
        XCTAssertEqual(role, .primary)
        XCTAssertEqual(startLeaf.command, .toolBrush)
        XCTAssertTrue(all.contains { $0.id == "empty.tip" && $0.slot == .emptyStateTip })
        let onboardingNodes = all.filter { $0.id.hasPrefix("onboarding.hint.") }
        XCTAssertLessThanOrEqual(onboardingNodes.count, 3, "at most three onboarding hints")
        XCTAssertEqual(onboardingNodes.count, OnboardingHint.allCases.count)

        // The first stroke creates the first object and ends the empty state.
        try addStroke(to: bridge)
        XCTAssertEqual(bridge.objectCount, 1)
        XCTAssertGreaterThan(bridge.generation, 0)
        canvas.documentDidMutate()
        XCTAssertFalse(canvas.documentEmpty)
        XCTAssertTrue(EmptyStatePresenter.present(
            documentEmpty: canvas.documentEmpty,
            recent: [],
            hints: OnboardingHint.allCases,
            target: .pad
        ).isEmpty)
    }

    func testOnboardingDismissalPersistsAcrossRelaunch() {
        let suite = "empty.onboarding.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        addTeardownBlock {
            defaults.removePersistentDomain(forName: suite)
        }
        XCTAssertLessThanOrEqual(OnboardingHint.allCases.count, 3)
        XCTAssertEqual(OnboardingHint.allCases.count, 3)
        XCTAssertEqual(OnboardingStore.maxHints, 3)
        XCTAssertFalse(OnboardingHint.palette.labelKey.isEmpty)

        let firstLaunch = OnboardingStore(defaults: defaults)
        XCTAssertEqual(firstLaunch.visibleHints, OnboardingHint.allCases)
        XCTAssertFalse(firstLaunch.isDismissed)

        firstLaunch.dismiss(.palette)
        let afterSingleDismiss = OnboardingStore(defaults: defaults)
        XCTAssertEqual(afterSingleDismiss.visibleHints, [.undo, .insert])
        XCTAssertFalse(afterSingleDismiss.isDismissed)

        afterSingleDismiss.dismissAll()
        let relaunch = OnboardingStore(defaults: defaults)
        XCTAssertTrue(relaunch.visibleHints.isEmpty)
        XCTAssertTrue(relaunch.isDismissed)
        XCTAssertEqual(relaunch.dismissedHints, Set(OnboardingHint.allCases))
    }

    func testEmptyStateRecentShowsAtMostEightThumbnails() throws {
        let ids = (0..<10).map { _ in DocumentId() }
        let metas = ids.enumerated().map { index, id in
            DocumentMeta(
                id: id,
                displayName: "Board \(index)",
                modifiedAt: Date(timeIntervalSince1970: 1_700_000_000 + Double(index) * 60),
                generation: 1,
                thumbnailGeneration: 1
            )
        }
        // Pass ascending input: the presenter still picks the newest 8.
        let nodes = EmptyStatePresenter.present(
            documentEmpty: true,
            recent: metas,
            hints: [],
            target: .pad
        )
        for node in nodes {
            XCTAssertNoThrow(try UiNodeValidator.validate(node))
        }
        let all = nodes.flatMap(collectNodes)
        let thumbs = all.compactMap { node -> Leaf? in
            guard case .leaf(let leaf) = node.content, leaf.kind == .imageThumb else {
                return nil
            }
            return leaf
        }
        XCTAssertEqual(thumbs.count, 8, "Recent shows at most 8 thumbnails")
        let expected = (2..<10).reversed().map { ids[$0].rawValue }
        let refs: [String] = thumbs.compactMap { leaf in
            guard case .imageThumb(let documentRef, _, _) = leaf.fields else { return nil }
            return documentRef
        }
        XCTAssertEqual(refs, expected, "Recent is ordered modified desc")
        XCTAssertEqual(Set(all.map(\.id)).count, all.count, "empty-state node ids are unique")

        let emptyRecent = EmptyStatePresenter.present(
            documentEmpty: true,
            recent: [],
            hints: [],
            target: .pad
        ).flatMap(collectNodes)
        XCTAssertTrue(emptyRecent.contains { $0.id == "empty.recent.empty" })
        XCTAssertEqual(
            EmptyStatePresenter.tipKey(for: .simulator),
            "empty.tip.simulator"
        )
        XCTAssertEqual(EmptyStatePresenter.tipKey(for: .pad), "empty.tip.pad")
    }

    func testStringsCatalogsAreSymmetric() {
        let english = Strings.en
        let russian = Strings.ru
        XCTAssertEqual(
            Set(english.keys),
            Set(russian.keys),
            "en and ru catalogs must have identical key sets"
        )
        for key in english.keys {
            let en = english[key] ?? ""
            let ru = russian[key] ?? ""
            XCTAssertFalse(en.isEmpty, "empty en value for \(key)")
            XCTAssertFalse(ru.isEmpty, "empty ru value for \(key)")
        }
        let requiredNewKeys: [I18nKey] = [
            "error.format_too_new",
            "error.malformed",
            "error.limit",
            "library.title",
            "library.empty",
            "library.thumb",
            "library.delete.confirm",
            "empty.open_board",
            "empty.tip.pad",
            "empty.tip.simulator",
            "onboarding.hint.palette",
            "onboarding.hint.undo",
            "onboarding.hint.insert",
            "warning.replica_missing",
            "export.disabled.empty",
            "export.background.canvas",
            "export.background.white",
            "export.scale.1x",
            "export.scale.2x",
            "export.scale.3x",
        ]
        for key in requiredNewKeys {
            XCTAssertNotNil(english[key], "missing en key \(key)")
            XCTAssertNotNil(russian[key], "missing ru key \(key)")
            XCTAssertNotEqual(english[key], key)
            XCTAssertNotEqual(russian[key], key)
        }
    }
}
