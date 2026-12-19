import Foundation
import XCTest
@testable import FastFormDemo

/// Inline executor for deterministic library tests.
private final class InlineLibraryIO: DocumentIOExecutor {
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

/// Deterministic scheduling seam for the library and its sessions.
private final class LibraryTestScheduler: DocumentScheduling {
    private final class Token: DocumentCancelToken {
        var isCancelled = false
        func cancel() { isCancelled = true }
    }

    var current: TimeInterval
    private var scheduled: [(due: TimeInterval, token: Token)] = []

    init(now: TimeInterval = 1_000) {
        current = now
    }

    var now: TimeInterval { current }

    func schedule(
        after delay: TimeInterval,
        _ work: @escaping () -> Void
    ) -> DocumentCancelToken {
        let token = Token()
        scheduled.append((current + delay, token))
        return token
    }

    func advance(by delta: TimeInterval) {
        current += delta
    }
}

/// Recording engine that delegates every real operation to the FFI engine
/// and observes the clone call.
private final class RecordingLibraryEngine: LibraryDocumentEngine {
    let base = FfLibraryDocumentEngine()
    private(set) var cloneCalls: [DocumentId] = []
    private(set) var openCalls = 0

    func makeEmptyDocument(id: DocumentId) throws -> FastForm {
        try base.makeEmptyDocument(id: id)
    }

    func openDocument(
        bytes: [UInt8],
        replica: DocumentReplica?,
        id: DocumentId
    ) throws -> FastForm {
        openCalls += 1
        return try base.openDocument(bytes: bytes, replica: replica, id: id)
    }

    func cloneDocument(_ bridge: FastForm, newId: DocumentId) throws -> FastForm {
        cloneCalls.append(newId)
        return try base.cloneDocument(bridge, newId: newId)
    }
}

/// Engine that fails open with a chosen FFI status while real documents still
/// work for the other operations.
private final class ThrowingOpenEngine: LibraryDocumentEngine {
    let status: Int32
    private let base = FfLibraryDocumentEngine()

    init(status: Int32) {
        self.status = status
    }

    func makeEmptyDocument(id: DocumentId) throws -> FastForm {
        try base.makeEmptyDocument(id: id)
    }

    func openDocument(
        bytes: [UInt8],
        replica: DocumentReplica?,
        id: DocumentId
    ) throws -> FastForm {
        _ = bytes
        _ = replica
        _ = id
        throw FastFormError(operation: "ff_doc_create_ex", status: status)
    }

    func cloneDocument(_ bridge: FastForm, newId: DocumentId) throws -> FastForm {
        try base.cloneDocument(bridge, newId: newId)
    }
}

/// Library file copy on open, error mapping, clone-based duplicate and
/// recent ordering (`plan/59` Task 18, `design/48 §1.10`, `§2.6`, `§2.13`).
final class LibraryTests: XCTestCase {
    private func makeRoot() throws -> URL {
        let root = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("ff-library-\(UUID().uuidString)", isDirectory: true)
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
        second.x = 30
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

    private func makeExternalDocument(
        in directory: URL,
        name: String = "Moodboard.fastform"
    ) throws -> URL {
        let bridge = try FastForm(actor: 1)
        try addStroke(to: bridge)
        let bytes = try bridge.saveDocument()
        let url = directory.appendingPathComponent(name)
        try Data(bytes).write(to: url)
        return url
    }

    private func writeLibraryDocument(
        root: URL,
        id: DocumentId,
        name: String,
        modifiedAt: Date,
        bytes: [UInt8],
        replica: DocumentReplica
    ) throws {
        let fileSystem = LocalDocumentFileSystem()
        let meta = DocumentMeta(
            id: id,
            displayName: name,
            modifiedAt: modifiedAt,
            generation: 0
        )
        try fileSystem.createDirectory(at: meta.documentDirectoryURL(in: root))
        try fileSystem.write(Data(bytes), to: meta.documentFileURL(in: root))
        try fileSystem.write(try replica.jsonData(), to: meta.replicaURL(in: root))
        try FileManager.default.setAttributes(
            [.modificationDate: modifiedAt],
            ofItemAtPath: meta.documentFileURL(in: root).path
        )
    }

    // MARK: - New

    func testNewDocumentOpensCanvas() throws {
        let root = try makeRoot()
        let scheduler = LibraryTestScheduler()
        let library = LibraryPresenter(
            root: root,
            io: InlineLibraryIO(),
            scheduler: scheduler
        )

        let opened = try library.newDocument()
        XCTAssertEqual(opened.bridge.objectCount, 0, "New creates an empty FfDoc")
        XCTAssertEqual(opened.bridge.generation, 0)
        XCTAssertEqual(opened.meta.id.rawValue, opened.bridge.documentID)
        XCTAssertEqual(opened.session.state, .clean)
        XCTAssertNil(opened.warningKey)
        XCTAssertTrue(library.items.isEmpty)
        XCTAssertTrue(library.isEmpty)
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: opened.meta.documentFileURL(in: root).path),
            "the file appears only after the first autosave"
        )

        let canvas = CanvasPresenter(
            bridge: opened.bridge,
            cameraStore: UserDefaults(suiteName: "library.new.\(UUID().uuidString)")!
        )
        XCTAssertEqual(canvas.documentRef, opened.meta.id.rawValue)
        XCTAssertTrue(canvas.documentEmpty)
        XCTAssertFalse(canvas.undoEnabled)
        XCTAssertFalse(canvas.redoEnabled)

        try addStroke(to: opened.bridge)
        canvas.attach(documentSession: opened.session)
        canvas.documentDidMutate()
        XCTAssertEqual(opened.session.state, .dirty)
        scheduler.advance(by: 2)
        opened.session.saveNow()
        XCTAssertEqual(opened.session.state, .clean)
        XCTAssertTrue(FileManager.default.fileExists(atPath: opened.meta.documentFileURL(in: root).path))
    }

    // MARK: - Open

    func testOpenCopiesFileIntoLibrary() throws {
        let root = try makeRoot()
        let externalRoot = try makeRoot()
        let externalURL = try makeExternalDocument(in: externalRoot)
        let originalBytes = try Data(contentsOf: externalURL)
        let library = LibraryPresenter(root: root, io: InlineLibraryIO())

        let opened = try XCTUnwrap(library.openExternal(url: externalURL))
        XCTAssertEqual(
            opened.warningKey,
            "warning.replica_missing",
            "a missing sidecar starts a fresh actor and warns"
        )
        XCTAssertEqual(opened.bridge.objectCount, 1, "objects survive the open")
        XCTAssertEqual(opened.meta.displayName, "Moodboard")
        XCTAssertNotEqual(opened.meta.id.rawValue, "")

        let copyURL = opened.meta.documentFileURL(in: root)
        XCTAssertTrue(copyURL.path.contains("/\(DocumentMeta.documentsDirectoryName)/\(opened.meta.id.rawValue)/"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: copyURL.path))
        XCTAssertEqual(try Data(contentsOf: copyURL), originalBytes, "the copied bytes are preserved")
        XCTAssertEqual(
            try Data(contentsOf: externalURL),
            originalBytes,
            "the picked external file is never modified"
        )
        let replicaURL = opened.meta.replicaURL(in: root)
        XCTAssertEqual(
            replicaURL.deletingLastPathComponent().standardizedFileURL,
            copyURL.deletingLastPathComponent().standardizedFileURL
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: replicaURL.path))

        let thumbnailURL = opened.meta.thumbnailURL(in: root)
        XCTAssertEqual(
            thumbnailURL.pathComponents.suffix(3),
            ["Documents", "Thumbnails", "\(opened.meta.id.rawValue).png"]
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: thumbnailURL.path))

        library.reload()
        XCTAssertEqual(library.items.map(\.id), [opened.meta.id])
        XCTAssertEqual(library.recent.map(\.id), [opened.meta.id])
        XCTAssertEqual(library.thumbnailURL(for: opened.meta), thumbnailURL)

        let sidecarBefore = try Data(contentsOf: replicaURL)
        let reopened = try XCTUnwrap(library.openLibraryDocument(opened.meta))
        XCTAssertNil(reopened.warningKey, "the copied replica.json is read on open")
        XCTAssertEqual(reopened.bridge.objectCount, 1)
        let originalReplica = try opened.bridge.replicaValue()
        let reopenedReplica = try reopened.bridge.replicaValue()
        XCTAssertEqual(reopenedReplica.actor, originalReplica.actor)
        XCTAssertEqual(reopenedReplica.next_seq, originalReplica.next_seq)
        XCTAssertEqual(reopenedReplica.next_op, originalReplica.next_op)
        XCTAssertEqual(try Data(contentsOf: replicaURL), sidecarBefore)
    }

    func testOpenErrorMapsFormatTooNewMalformedLimit() throws {
        let root = try makeRoot()
        let externalRoot = try makeRoot()
        let dummyURL = externalRoot.appendingPathComponent("dummy.fastform")
        try Data([0x01, 0x02, 0x03]).write(to: dummyURL)

        let cases: [(Int32, I18nKey)] = [
            (12, "error.format_too_new"),
            (10, "error.malformed"),
            (4, "error.limit"),
        ]
        for (status, expectedKey) in cases {
            let library = LibraryPresenter(
                root: root,
                engine: ThrowingOpenEngine(status: status),
                io: InlineLibraryIO()
            )
            XCTAssertNil(library.openExternal(url: dummyURL))
            XCTAssertEqual(library.pendingDialog, .error, "status \(status) opens an error dialog")
            XCTAssertEqual(library.lastErrorKey, expectedKey)
            XCTAssertEqual(library.lastErrorStatus, status)
            XCTAssertEqual(FastFormError(operation: "ff_doc_create_ex", status: status).key, expectedKey)

            let english = Strings.text(expectedKey, locale: .en)
            let russian = Strings.text(expectedKey, locale: .ru)
            XCTAssertNotEqual(english, expectedKey, "the dialog must be localized, not a raw key")
            XCTAssertNotEqual(russian, expectedKey)
            XCTAssertNotEqual(english, russian)
            XCTAssertFalse(english.isEmpty)
            XCTAssertFalse(russian.isEmpty)
            library.dismissDialog()
            XCTAssertNil(library.pendingDialog)
        }

        // The production parser maps malformed container bytes to the same
        // localized error dialog.
        let malformedURL = externalRoot.appendingPathComponent("Broken.fastform")
        try Data("not a fastform container".utf8).write(to: malformedURL)
        let realLibrary = LibraryPresenter(root: root, io: InlineLibraryIO())
        XCTAssertNil(realLibrary.openExternal(url: malformedURL))
        XCTAssertEqual(realLibrary.pendingDialog, .error)
        XCTAssertEqual(realLibrary.lastErrorKey, "error.malformed")
        XCTAssertEqual(realLibrary.lastErrorStatus, 10)
    }

    // MARK: - Duplicate

    func testDuplicateUsesCloneWithNewDocumentId() throws {
        let root = try makeRoot()
        let externalRoot = try makeRoot()
        let externalURL = try makeExternalDocument(
            in: externalRoot,
            name: "Sketch.fastform"
        )
        let engine = RecordingLibraryEngine()
        let scheduler = LibraryTestScheduler()
        let library = LibraryPresenter(
            root: root,
            engine: engine,
            io: InlineLibraryIO(),
            scheduler: scheduler
        )
        let source = try XCTUnwrap(library.openExternal(url: externalURL))
        library.reload()
        let sourceMeta = try XCTUnwrap(library.items.first { $0.id == source.meta.id })
        let sourceFileURL = sourceMeta.documentFileURL(in: root)
        let sourceBytes = try Data(contentsOf: sourceFileURL)
        let sourceThumbnail = sourceMeta.thumbnailURL(in: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: sourceThumbnail.path))

        scheduler.advance(by: 10)
        let duplicate = try XCTUnwrap(library.duplicate(sourceMeta))

        XCTAssertEqual(engine.cloneCalls, [duplicate.meta.id], "Duplicate calls ff_doc_clone with the new id")
        XCTAssertNotEqual(duplicate.meta.id, sourceMeta.id, "a clone gets a new DocumentId")
        XCTAssertEqual(duplicate.bridge.documentID, duplicate.meta.id.rawValue)
        XCTAssertEqual(duplicate.bridge.objectCount, source.bridge.objectCount)
        let freshReplica = try duplicate.bridge.replicaValue()
        XCTAssertEqual(freshReplica.next_seq, 1, "the clone has a fresh replica")
        XCTAssertEqual(freshReplica.next_op, 2)
        let cloneHistory = try duplicate.bridge.historyState()
        XCTAssertFalse(cloneHistory.canUndo, "clone history is empty")
        XCTAssertEqual(cloneHistory.undoDepth, 0)

        let duplicateFileURL = duplicate.meta.documentFileURL(in: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: duplicateFileURL.path))
        XCTAssertNotEqual(try Data(contentsOf: duplicateFileURL), sourceBytes)
        XCTAssertEqual(try Data(contentsOf: sourceFileURL), sourceBytes, "the source handle/file is unchanged")
        let duplicateThumbnail = duplicate.meta.thumbnailURL(in: root)
        XCTAssertEqual(
            duplicateThumbnail.pathComponents.suffix(3),
            ["Documents", "Thumbnails", "\(duplicate.meta.id.rawValue).png"]
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: duplicateThumbnail.path))
        XCTAssertNotEqual(duplicateThumbnail, sourceThumbnail)

        library.reload()
        XCTAssertEqual(library.items.count, 2)
        XCTAssertEqual(library.recent.map(\.id), [duplicate.meta.id, sourceMeta.id])
    }

    // MARK: - Recent

    func testRecentIsAtMostEightModifiedDesc() throws {
        let root = try makeRoot()
        let base = Date(timeIntervalSince1970: 1_700_000_000)
        for index in 0..<10 {
            let id = DocumentId()
            let bridge = try FastForm(documentId: id.uuid, actor: 1)
            try addStroke(to: bridge, seed: UInt64(index + 1))
            let raw = try bridge.replicaValue()
            let replica = DocumentReplica(
                actor: raw.actor,
                nextSeq: raw.next_seq,
                nextOp: raw.next_op
            )
            try writeLibraryDocument(
                root: root,
                id: id,
                name: "Board \(index)",
                modifiedAt: base.addingTimeInterval(Double(index) * 60),
                bytes: try bridge.saveDocument(),
                replica: replica
            )
        }
        let library = LibraryPresenter(root: root, io: InlineLibraryIO())
        XCTAssertEqual(library.items.count, 10)
        XCTAssertEqual(
            library.items.map(\.displayName),
            (0..<10).reversed().map { "Board \($0)" },
            "the library is sorted by modified desc"
        )
        XCTAssertEqual(library.recent.count, 8)
        XCTAssertEqual(
            library.recent.map(\.displayName),
            (2..<10).reversed().map { "Board \($0)" },
            "Recent is capped at 8, modified desc"
        )
        for meta in library.items {
            XCTAssertNil(library.thumbnailURL(for: meta), "missing thumbnails are not advertised")
        }
    }
}
