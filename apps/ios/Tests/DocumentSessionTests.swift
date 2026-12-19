import CoreGraphics
import Foundation
import ImageIO
import XCTest
@testable import FastFormDemo

/// Inline file I/O executor: deterministic completion on the calling thread.
private final class InlineDocumentIO: DocumentIOExecutor {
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

/// Deterministic scheduler that records due times instead of sleeping.
private final class ManualDocumentScheduler: DocumentScheduling {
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
    private(set) var requestedDelays: [TimeInterval] = []
    private(set) var firedAt: [TimeInterval] = []

    var now: TimeInterval { current }

    func schedule(
        after delay: TimeInterval,
        _ work: @escaping () -> Void
    ) -> DocumentCancelToken {
        requestedDelays.append(delay)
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
            firedAt.append(current)
            next.work()
        }
        current = target
    }
}

/// Records the atomic save primitive order while delegating to the real
/// local file system.
private final class RecordingDocumentFileSystem: DocumentFileSystem {
    struct Event {
        let op: String
        let url: URL
        let destination: URL?
    }

    private let base = LocalDocumentFileSystem()
    private(set) var events: [Event] = []

    func createDirectory(at url: URL) throws {
        events.append(Event(op: "mkdir", url: url, destination: nil))
        try base.createDirectory(at: url)
    }

    func isDirectory(at url: URL) -> Bool {
        base.isDirectory(at: url)
    }

    func makeTemporaryURL(in directory: URL) throws -> URL {
        let url = try base.makeTemporaryURL(in: directory)
        events.append(Event(op: "temp", url: url, destination: nil))
        return url
    }

    func write(_ data: Data, to url: URL) throws {
        events.append(Event(op: "write", url: url, destination: nil))
        try base.write(data, to: url)
    }

    func fsync(_ url: URL) throws {
        events.append(Event(op: "fsync", url: url, destination: nil))
        try base.fsync(url)
    }

    func rename(_ source: URL, to destination: URL) throws {
        events.append(Event(op: "rename", url: source, destination: destination))
        try base.rename(source, to: destination)
    }

    func remove(_ url: URL) throws {
        events.append(Event(op: "remove", url: url, destination: nil))
        try base.remove(url)
    }

    func read(_ url: URL) throws -> Data {
        try base.read(url)
    }

    func exists(_ url: URL) -> Bool {
        base.exists(url)
    }

    func modificationDate(_ url: URL) throws -> Date {
        try base.modificationDate(url)
    }

    func contents(of directory: URL) throws -> [URL] {
        try base.contents(of: directory)
    }
}

/// Records which thread executes every file operation.
private final class ThreadRecordingFileSystem: DocumentFileSystem {
    struct ThreadSample {
        let op: String
        let thread: ObjectIdentifier
        let isMain: Bool
    }

    private let base = LocalDocumentFileSystem()
    private(set) var samples: [ThreadSample] = []

    private func record(_ op: String) {
        samples.append(ThreadSample(
            op: op,
            thread: ObjectIdentifier(Thread.current),
            isMain: Thread.isMainThread
        ))
    }

    func createDirectory(at url: URL) throws {
        record("mkdir")
        try base.createDirectory(at: url)
    }

    func isDirectory(at url: URL) -> Bool {
        base.isDirectory(at: url)
    }

    func makeTemporaryURL(in directory: URL) throws -> URL {
        record("temp")
        return try base.makeTemporaryURL(in: directory)
    }

    func write(_ data: Data, to url: URL) throws {
        record("write")
        try base.write(data, to: url)
    }

    func fsync(_ url: URL) throws {
        record("fsync")
        try base.fsync(url)
    }

    func rename(_ source: URL, to destination: URL) throws {
        record("rename")
        try base.rename(source, to: destination)
    }

    func remove(_ url: URL) throws {
        record("remove")
        try base.remove(url)
    }

    func read(_ url: URL) throws -> Data {
        try base.read(url)
    }

    func exists(_ url: URL) -> Bool {
        base.exists(url)
    }

    func modificationDate(_ url: URL) throws -> Date {
        try base.modificationDate(url)
    }

    func contents(of directory: URL) throws -> [URL] {
        try base.contents(of: directory)
    }
}

/// Autosave debounce/background save, atomic temp→fsync→rename ordering,
/// off-main file I/O, replica sidecar, thumbnail generation, and the
/// HistoryState/UndoManager wiring (`plan/59` Task 18, `design/48 §2.12–2.13`,
/// `§1.10`).
final class DocumentSessionTests: XCTestCase {
    private func makeRoot() throws -> URL {
        let root = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("ff-document-session-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock {
            try? FileManager.default.removeItem(at: root)
        }
        return root
    }

    private func defaults() -> UserDefaults {
        UserDefaults(suiteName: "document.session.tests.\(UUID().uuidString)")!
    }

    private func addStroke(
        to bridge: FastForm,
        from: (Float, Float) = (10, 10),
        to: (Float, Float) = (30, 10),
        seed: UInt64 = 7
    ) throws {
        var params = FfBrushParams()
        params.size = 4
        params.opacity = 1
        params.color = 0xFF1C1815
        params.reserved = 0
        let stroke = try bridge.beginStroke(params: params, seed: seed)
        var first = FfSample()
        first.x = from.0
        first.y = from.1
        first.pressure = 0.5
        first._reserved = 0
        first.t_micros = 1
        var second = FfSample()
        second.x = to.0
        second.y = to.1
        second.pressure = 0.5
        second._reserved = 0
        second.t_micros = 2
        try bridge.push([first, second], into: stroke)
        try bridge.flush(stroke)
        let bytes = try bridge.finish(stroke)
        bridge.free(stroke)
        try bridge.apply(bytes)
    }

    private func makeSession(
        bridge: FastForm,
        meta: DocumentMeta,
        root: URL,
        fileSystem: DocumentFileSystem = LocalDocumentFileSystem(),
        scheduler: DocumentScheduling = ManualDocumentScheduler(),
        io: DocumentIOExecutor = InlineDocumentIO()
    ) -> DocumentSession {
        DocumentSession(
            meta: meta,
            libraryRoot: root,
            encodeDocument: { try bridge.saveDocument() },
            readReplica: {
                let raw = try bridge.replicaValue()
                return DocumentReplica(
                    actor: raw.actor,
                    nextSeq: raw.next_seq,
                    nextOp: raw.next_op
                )
            },
            readGeneration: { bridge.generation },
            readBounds: { try? bridge.bounds() },
            fileSystem: fileSystem,
            scheduler: scheduler,
            io: io,
            errorKey: { ($0 as? FastFormError)?.key ?? "error.internal" },
            errorStatus: { ($0 as? FastFormError)?.status }
        )
    }

    // MARK: - Autosave

    func testAutosaveDebouncesTwoSeconds() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let scheduler = ManualDocumentScheduler()
        let id = DocumentId()
        let meta = DocumentMeta(
            id: id,
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = makeSession(
            bridge: bridge,
            meta: meta,
            root: root,
            scheduler: scheduler
        )

        try addStroke(to: bridge, seed: 1)
        session.markMutated()
        XCTAssertEqual(session.state, .dirty)
        XCTAssertEqual(scheduler.requestedDelays.last, 2.0, "autosave debounce is 2 s")

        scheduler.advance(by: 1.0)
        XCTAssertEqual(session.saveCount, 0, "nothing saves before the debounce")
        XCTAssertEqual(session.state, .dirty)

        try addStroke(to: bridge, from: (40, 10), to: (60, 10), seed: 2)
        session.markMutated()
        XCTAssertEqual(scheduler.requestedDelays.last, 2.0)
        XCTAssertEqual(session.saveCount, 0)

        scheduler.advance(by: 1.9)
        XCTAssertEqual(session.saveCount, 0, "the last mutation restarted the 2 s timer")
        XCTAssertEqual(session.state, .dirty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: meta.documentFileURL(in: root).path))

        scheduler.advance(by: 0.1)
        XCTAssertEqual(session.saveCount, 1, "autosave fires 2 s after the last mutation")
        XCTAssertEqual(scheduler.firedAt, [3.0])
        XCTAssertEqual(session.state, .clean)
        XCTAssertTrue(FileManager.default.fileExists(atPath: meta.documentFileURL(in: root).path))
    }

    func testBackgroundSavesImmediately() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let scheduler = ManualDocumentScheduler()
        let meta = DocumentMeta(
            id: DocumentId(),
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = makeSession(
            bridge: bridge,
            meta: meta,
            root: root,
            scheduler: scheduler
        )
        try addStroke(to: bridge)
        session.markMutated()
        scheduler.advance(by: 0.5)
        XCTAssertEqual(session.saveCount, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: meta.documentFileURL(in: root).path))

        session.applicationDidEnterBackground()
        XCTAssertEqual(session.saveCount, 1, "backgrounding saves immediately")
        XCTAssertEqual(session.state, .clean)
        XCTAssertTrue(FileManager.default.fileExists(atPath: meta.documentFileURL(in: root).path))

        scheduler.advance(by: 10)
        XCTAssertEqual(session.saveCount, 1, "the cancelled debounce does not save twice")
    }

    // MARK: - Atomic save

    func testSaveUsesTempFsyncRename() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let recorder = RecordingDocumentFileSystem()
        let meta = DocumentMeta(
            id: DocumentId(),
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = makeSession(
            bridge: bridge,
            meta: meta,
            root: root,
            fileSystem: recorder
        )
        try addStroke(to: bridge)
        session.markMutated()
        session.saveNow()

        let documentURL = meta.documentFileURL(in: root)
        let events = recorder.events
        let tempIndex = try XCTUnwrap(events.firstIndex { $0.op == "temp" })
        let tempURL = events[tempIndex].url

        XCTAssertEqual(tempURL.pathExtension, "tmp")
        XCTAssertEqual(
            tempURL.deletingLastPathComponent().standardizedFileURL,
            documentURL.deletingLastPathComponent().standardizedFileURL,
            "the temp file lives beside the destination for an atomic rename"
        )
        let writeIndex = try XCTUnwrap(events.firstIndex {
            $0.op == "write" && $0.url == tempURL
        })
        let fsyncIndex = try XCTUnwrap(events.firstIndex {
            $0.op == "fsync" && $0.url == tempURL
        })
        let renameIndex = try XCTUnwrap(events.firstIndex {
            $0.op == "rename" && $0.url == tempURL && $0.destination == documentURL
        })
        XCTAssertLessThan(tempIndex, writeIndex, "temp is allocated before writing")
        XCTAssertLessThan(writeIndex, fsyncIndex, "the bytes are written before fsync")
        XCTAssertLessThan(fsyncIndex, renameIndex, "fsync happens before the atomic rename")
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: tempURL.path),
            "the temp file is gone after the rename"
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: documentURL.path))
        XCTAssertEqual(session.state, .clean)
    }

    func testSaveFileIoIsOffMainThread() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let fileSystem = ThreadRecordingFileSystem()
        let ownerThread = ObjectIdentifier(Thread.current)
        let ownerIsMain = Thread.isMainThread
        var encodeThread: ObjectIdentifier?
        var encodeIsMain = false
        var replicaThread: ObjectIdentifier?
        let meta = DocumentMeta(
            id: DocumentId(),
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = DocumentSession(
            meta: meta,
            libraryRoot: root,
            encodeDocument: {
                encodeThread = ObjectIdentifier(Thread.current)
                encodeIsMain = Thread.isMainThread
                return try bridge.saveDocument()
            },
            readReplica: {
                replicaThread = ObjectIdentifier(Thread.current)
                let raw = try bridge.replicaValue()
                return DocumentReplica(
                    actor: raw.actor,
                    nextSeq: raw.next_seq,
                    nextOp: raw.next_op
                )
            },
            readGeneration: { bridge.generation },
            readBounds: { try? bridge.bounds() },
            fileSystem: fileSystem,
            scheduler: ManualDocumentScheduler(),
            io: DispatchDocumentIOExecutor()
        )
        try addStroke(to: bridge)
        session.markMutated()
        session.cancelPendingAutosave()

        let saved = expectation(description: "save completes")
        var saveResult: Result<Void, Error>?
        session.saveNow { result in
            saveResult = result
            saved.fulfill()
        }
        wait(for: [saved], timeout: 5)

        guard case .success = try XCTUnwrap(saveResult) else {
            return XCTFail("save must succeed")
        }
        XCTAssertEqual(encodeThread, ownerThread, "ff_doc_save runs on the owner thread")
        XCTAssertEqual(encodeIsMain, ownerIsMain)
        XCTAssertEqual(replicaThread, ownerThread, "ff_doc_replica runs on the owner thread")
        XCTAssertFalse(fileSystem.samples.isEmpty)
        for sample in fileSystem.samples {
            XCTAssertNotEqual(
                sample.thread,
                ownerThread,
                "file I/O `\(sample.op)` must not run on the owner thread"
            )
            if ownerIsMain {
                XCTAssertFalse(sample.isMain, "file I/O `\(sample.op)` must be off-main")
            }
        }
        XCTAssertEqual(session.state, .clean)
    }

    func testSaveWritesReplicaSidecar() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let meta = DocumentMeta(
            id: DocumentId(),
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = makeSession(bridge: bridge, meta: meta, root: root)
        try addStroke(to: bridge)
        session.markMutated()
        session.saveNow()

        let replicaURL = meta.replicaURL(in: root)
        let documentURL = meta.documentFileURL(in: root)
        XCTAssertEqual(
            replicaURL.deletingLastPathComponent().standardizedFileURL,
            documentURL.deletingLastPathComponent().standardizedFileURL,
            "replica.json is written beside the .fastform file"
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: replicaURL.path))

        let expected = try bridge.replicaValue()
        let data = try Data(contentsOf: replicaURL)
        let decoded = try DocumentReplica.decode(data)
        XCTAssertEqual(decoded.actor, expected.actor)
        XCTAssertEqual(decoded.nextSeq, expected.next_seq)
        XCTAssertEqual(decoded.nextOp, expected.next_op)
        let text = try XCTUnwrap(String(data: data, encoding: .utf8))
        XCTAssertTrue(text.contains("\"actor\""))
        XCTAssertTrue(text.contains("\"next_seq\""))
        XCTAssertTrue(text.contains("\"next_op\""))
    }

    func testThumbnailWrittenOnSaveAndInvalidatedByGeneration() throws {
        let root = try makeRoot()
        let bridge = try FastForm(actor: 1)
        let id = DocumentId()
        let meta = DocumentMeta(
            id: id,
            displayName: "Board",
            modifiedAt: Date(timeIntervalSince1970: 0),
            generation: bridge.generation
        )
        let session = makeSession(bridge: bridge, meta: meta, root: root)
        try addStroke(to: bridge)

        session.markMutated()
        XCTAssertNil(session.meta.thumbnailGeneration)
        XCTAssertFalse(session.meta.thumbnailIsValid)
        session.saveNow()

        let firstGeneration = bridge.generation
        let thumbnailURL = session.meta.thumbnailURL(in: root)
        XCTAssertEqual(
            thumbnailURL.pathComponents.suffix(3),
            ["Documents", "Thumbnails", "\(id.rawValue).png"]
        )
        XCTAssertTrue(FileManager.default.fileExists(atPath: thumbnailURL.path))
        XCTAssertEqual(session.meta.thumbnailGeneration, firstGeneration)
        XCTAssertTrue(session.meta.thumbnailIsValid)
        let png = try Data(contentsOf: thumbnailURL)
        XCTAssertEqual(Array(png.prefix(8)), [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        let source = try XCTUnwrap(CGImageSourceCreateWithData(png as CFData, nil))
        XCTAssertNotNil(CGImageSourceCreateImageAtIndex(source, 0, nil))

        // The next mutation advances generation and invalidates the old
        // thumbnail until the next save writes a fresh one.
        try addStroke(to: bridge, from: (50, 10), to: (70, 10), seed: 8)
        session.markMutated()
        let secondGeneration = bridge.generation
        XCTAssertGreaterThan(secondGeneration, firstGeneration)
        XCTAssertEqual(session.meta.generation, secondGeneration)
        XCTAssertNil(session.meta.thumbnailGeneration)
        XCTAssertFalse(session.meta.thumbnailIsValid)

        session.saveNow()
        XCTAssertEqual(session.meta.thumbnailGeneration, secondGeneration)
        XCTAssertTrue(session.meta.thumbnailIsValid)
        XCTAssertTrue(FileManager.default.fileExists(atPath: thumbnailURL.path))
    }

    // MARK: - Undo/redo wiring

    func testUndoRedoDisabledFromHistory() throws {
        let bridge = try FastForm(actor: 1)
        let canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults())
        try addStroke(to: bridge)
        canvas.documentDidMutate()

        XCTAssertTrue(canvas.history.canUndo)
        XCTAssertFalse(canvas.history.canRedo)
        XCTAssertEqual(canvas.history.undoDepth, 1)
        XCTAssertTrue(canvas.undoEnabled)
        XCTAssertFalse(canvas.redoEnabled)

        let saved = try bridge.saveDocument()
        let reopened = try FastForm.open(
            bytes: saved,
            replica: nil,
            documentId: UUID()
        )
        canvas.openDocument(reopened)

        XCTAssertFalse(canvas.history.canUndo, "after reopen can_undo is false")
        XCTAssertFalse(canvas.history.canRedo, "after reopen can_redo is false")
        XCTAssertEqual(canvas.history.undoDepth, 0)
        XCTAssertEqual(canvas.history.redoDepth, 0)
        XCTAssertFalse(canvas.undoEnabled, "the Undo button is disabled")
        XCTAssertFalse(canvas.redoEnabled, "the Redo button is disabled")

        // The history snapshot continues to come from ff_doc_history.
        try addStroke(to: reopened, seed: 42)
        canvas.documentDidMutate()
        XCTAssertTrue(canvas.undoEnabled)
        XCTAssertFalse(canvas.redoEnabled)
        XCTAssertEqual(canvas.history.undoDepth, 1)

        canvas.undo()
        XCTAssertFalse(canvas.history.canUndo)
        XCTAssertTrue(canvas.history.canRedo)
        XCTAssertFalse(canvas.undoEnabled)
        XCTAssertTrue(canvas.redoEnabled)
    }

    func testUndoManagerRemoveAllActionsOnOpen() throws {
        let bridge = try FastForm(actor: 1)
        let undo = UndoManager()
        let canvas = CanvasPresenter(
            bridge: bridge,
            cameraStore: defaults(),
            undoManager: undo
        )
        try addStroke(to: bridge)
        canvas.documentDidMutate()
        XCTAssertTrue(undo.canUndo, "a mutation registers one system undo action")

        var staleUndoFired = false
        undo.registerUndo(withTarget: self) { _ in staleUndoFired = true }
        XCTAssertTrue(undo.canUndo)
        let oldGeneration = bridge.generation
        let oldCount = bridge.objectCount

        let replacement = try FastForm(actor: 2)
        canvas.openDocument(replacement)

        XCTAssertFalse(undo.canUndo, "opening a document clears host undo actions")
        XCTAssertFalse(undo.canRedo)
        undo.undo()
        XCTAssertFalse(staleUndoFired, "a stale host undo cannot fire after the switch")
        XCTAssertEqual(bridge.generation, oldGeneration)
        XCTAssertEqual(bridge.objectCount, oldCount)
        XCTAssertEqual(canvas.documentRef, replacement.documentID)
        XCTAssertFalse(canvas.history.canUndo)
        XCTAssertFalse(canvas.undoEnabled)
        XCTAssertFalse(canvas.redoEnabled)
    }

    func testStaleUndoUnavailableAfterReopen() throws {
        let bridge = try FastForm(actor: 1)
        let canvas = CanvasPresenter(bridge: bridge, cameraStore: defaults())
        try addStroke(to: bridge)
        canvas.documentDidMutate()
        XCTAssertTrue(canvas.undoEnabled)
        let saved = try bridge.saveDocument()

        let reopened = try FastForm.open(
            bytes: saved,
            replica: nil,
            documentId: UUID()
        )
        let reopenedCanvas = CanvasPresenter(
            bridge: reopened,
            cameraStore: defaults()
        )
        let reopenedGeneration = reopened.generation
        let reopenedCount = reopened.objectCount

        XCTAssertFalse(reopenedCanvas.history.canUndo)
        XCTAssertFalse(reopenedCanvas.undoEnabled)
        reopenedCanvas.undo()
        XCTAssertEqual(reopened.generation, reopenedGeneration)
        XCTAssertEqual(reopened.objectCount, reopenedCount)
        XCTAssertFalse(reopenedCanvas.history.canUndo)
        XCTAssertFalse(reopenedCanvas.history.canRedo)

        let replacement = try FastForm(actor: 2)
        canvas.openDocument(replacement)
        XCTAssertFalse(canvas.undoManager.canUndo)
        canvas.undo()
        XCTAssertEqual(replacement.generation, 0)
        XCTAssertEqual(bridge.objectCount, 1, "the previous document's undo is unreachable")
    }
}
