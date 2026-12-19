import Darwin
import Dispatch
import Foundation

/// Minimal file-system primitives used by document persistence
/// (`design/48 §2.13`). The protocol keeps the temp → fsync → atomic rename
/// order observable in host tests while production uses real POSIX calls.
protocol DocumentFileSystem: AnyObject {
    func createDirectory(at url: URL) throws
    func isDirectory(at url: URL) -> Bool
    func makeTemporaryURL(in directory: URL) throws -> URL
    func write(_ data: Data, to url: URL) throws
    func fsync(_ url: URL) throws
    func rename(_ source: URL, to destination: URL) throws
    func remove(_ url: URL) throws
    func read(_ url: URL) throws -> Data
    func exists(_ url: URL) -> Bool
    func modificationDate(_ url: URL) throws -> Date
    func contents(of directory: URL) throws -> [URL]
}

/// Production file-system implementation: writes the temp file beside the
/// destination, flushes it with `fsync`, then replaces the destination with
/// a POSIX atomic `rename`.
final class LocalDocumentFileSystem: DocumentFileSystem {
    private let manager = FileManager.default

    func createDirectory(at url: URL) throws {
        try manager.createDirectory(
            at: url,
            withIntermediateDirectories: true,
            attributes: nil
        )
    }

    func isDirectory(at url: URL) -> Bool {
        var isDirectory: ObjCBool = false
        let exists = manager.fileExists(atPath: url.path, isDirectory: &isDirectory)
        return exists && isDirectory.boolValue
    }

    func makeTemporaryURL(in directory: URL) throws -> URL {
        directory.appendingPathComponent(".\(UUID().uuidString).tmp")
    }

    func write(_ data: Data, to url: URL) throws {
        try data.write(to: url, options: [])
    }

    func fsync(_ url: URL) throws {
        let handle = try FileHandle(forUpdating: url)
        defer { try? handle.close() }
        try handle.synchronize()
    }

    func rename(_ source: URL, to destination: URL) throws {
        let result = source.withUnsafeFileSystemRepresentation { sourcePath in
            destination.withUnsafeFileSystemRepresentation { destinationPath in
                guard let sourcePath, let destinationPath else { return Int32(-1) }
                return Darwin.rename(sourcePath, destinationPath)
            }
        }
        if result != 0 {
            let code = errno
            throw NSError(
                domain: NSPOSIXErrorDomain,
                code: Int(code),
                userInfo: [NSFilePathErrorKey: source.path]
            )
        }
    }

    func remove(_ url: URL) throws {
        if manager.fileExists(atPath: url.path) {
            try manager.removeItem(at: url)
        }
    }

    func read(_ url: URL) throws -> Data {
        try Data(contentsOf: url)
    }

    func exists(_ url: URL) -> Bool {
        manager.fileExists(atPath: url.path)
    }

    func modificationDate(_ url: URL) throws -> Date {
        let values = try url.resourceValues(forKeys: [.contentModificationDateKey])
        return values.contentModificationDate ?? Date(timeIntervalSince1970: 0)
    }

    func contents(of directory: URL) throws -> [URL] {
        try manager.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.isDirectoryKey, .contentModificationDateKey],
            options: []
        )
    }
}

/// Executes file I/O off the owner thread (`design/48 §2.13`).
protocol DocumentIOExecutor: AnyObject {
    func execute(
        _ work: @escaping () throws -> Void,
        completion: @escaping (Result<Void, Error>) -> Void
    )
    func executeAndWait<T>(_ work: @escaping () throws -> T) throws -> T
}

/// Production executor over a dedicated utility queue.
final class DispatchDocumentIOExecutor: DocumentIOExecutor {
    private let queue: DispatchQueue

    init(label: String = "dev.fastform.document.io") {
        queue = DispatchQueue(label: label, qos: .utility)
    }

    func execute(
        _ work: @escaping () throws -> Void,
        completion: @escaping (Result<Void, Error>) -> Void
    ) {
        queue.async {
            let result: Result<Void, Error>
            do {
                try work()
                result = .success(())
            } catch {
                result = .failure(error)
            }
            completion(result)
        }
    }

    func executeAndWait<T>(_ work: @escaping () throws -> T) throws -> T {
        try queue.sync(execute: work)
    }
}

/// A cancellable scheduled autosave.
protocol DocumentCancelToken: AnyObject {
    func cancel()
}

/// Debounce clock/scheduler seam (`autosave = 2 s`, `design/48 §2.13`).
protocol DocumentScheduling: AnyObject {
    var now: TimeInterval { get }
    func schedule(
        after delay: TimeInterval,
        _ work: @escaping () -> Void
    ) -> DocumentCancelToken
}

private final class DispatchDocumentCancelToken: DocumentCancelToken {
    private let item: DispatchWorkItem

    init(item: DispatchWorkItem) {
        self.item = item
    }

    func cancel() {
        item.cancel()
    }
}

/// Production scheduler: wall-clock time for `modifiedAt` and a dispatch
/// timer for the 2 s debounce.
final class DispatchDocumentScheduler: DocumentScheduling {
    private let queue: DispatchQueue

    init(queue: DispatchQueue = .main) {
        self.queue = queue
    }

    var now: TimeInterval {
        Date().timeIntervalSince1970
    }

    func schedule(
        after delay: TimeInterval,
        _ work: @escaping () -> Void
    ) -> DocumentCancelToken {
        let item = DispatchWorkItem(block: work)
        queue.asyncAfter(deadline: .now() + delay, execute: item)
        return DispatchDocumentCancelToken(item: item)
    }
}

/// The per-document save lifecycle (`design/48 §2.13`):
///
/// - `clean | dirty | saving | failed`;
/// - 2 s debounce after the last mutation; backgrounding saves immediately;
/// - save: `encodeDocument` (`ff_doc_save`) and `readReplica`
///   (`ff_doc_replica`) on the owner thread, then temp file → `fsync` →
///   atomic rename plus adjacent `replica.json` off-main;
/// - thumbnail written on save and invalidated whenever generation changes.
final class DocumentSession {
    static let autosaveDebounce: TimeInterval = 2.0

    let libraryRoot: URL
    private(set) var meta: DocumentMeta
    private(set) var state: SaveState = .clean
    private(set) var lastErrorKey: I18nKey?
    private(set) var lastErrorStatus: Int32?
    private(set) var saveCount = 0
    private(set) var lastSavedAt: Date?

    private let encodeDocument: () throws -> [UInt8]
    private let readReplica: () throws -> DocumentReplica
    private let readGeneration: () -> UInt64
    private let readBounds: () -> RectRef?
    private let renderThumbnail: (RectRef, UInt64) -> Data
    private let fileSystem: DocumentFileSystem
    private let scheduler: DocumentScheduling
    private let io: DocumentIOExecutor
    private let errorKey: (Error) -> I18nKey
    private let errorStatus: (Error) -> Int32?

    private var debounceToken: DocumentCancelToken?
    private var isSaving = false
    private var pendingDirtyWhileSaving = false
    private var observers: [(DocumentSession) -> Void] = []

    init(
        meta: DocumentMeta,
        libraryRoot: URL,
        encodeDocument: @escaping () throws -> [UInt8],
        readReplica: @escaping () throws -> DocumentReplica,
        readGeneration: @escaping () -> UInt64,
        readBounds: @escaping () -> RectRef? = { nil },
        renderThumbnail: @escaping (RectRef, UInt64) -> Data = {
            ThumbnailRenderer.render(bounds: $0, generation: $1)
        },
        fileSystem: DocumentFileSystem = LocalDocumentFileSystem(),
        scheduler: DocumentScheduling = DispatchDocumentScheduler(),
        io: DocumentIOExecutor = DispatchDocumentIOExecutor(),
        errorKey: @escaping (Error) -> I18nKey = { _ in "error.internal" },
        errorStatus: @escaping (Error) -> Int32? = { _ in nil }
    ) {
        self.meta = meta
        self.libraryRoot = libraryRoot
        self.encodeDocument = encodeDocument
        self.readReplica = readReplica
        self.readGeneration = readGeneration
        self.readBounds = readBounds
        self.renderThumbnail = renderThumbnail
        self.fileSystem = fileSystem
        self.scheduler = scheduler
        self.io = io
        self.errorKey = errorKey
        self.errorStatus = errorStatus
    }

    deinit {
        debounceToken?.cancel()
    }

    /// Adds a state observer; observers run on the owner thread after every
    /// state/meta transition.
    func observe(_ observer: @escaping (DocumentSession) -> Void) {
        observers.append(observer)
    }

    /// Marks a document mutation: generation advances, the stale thumbnail
    /// is invalidated, and the 2 s autosave debounce restarts.
    func markMutated() {
        let generation = readGeneration()
        meta.markMutated(generation: generation)
        lastErrorKey = nil
        lastErrorStatus = nil
        if isSaving {
            pendingDirtyWhileSaving = true
        } else {
            state = .dirty
            scheduleAutosave()
        }
        notifyObservers()
    }

    /// Backgrounding saves immediately, cancelling any pending debounce.
    func applicationDidEnterBackground() {
        cancelPendingAutosave()
        guard state == .dirty || state == .failed else { return }
        performSave(completion: nil)
    }

    /// Saves immediately, bypassing the autosave debounce.
    func saveNow(completion: ((Result<Void, Error>) -> Void)? = nil) {
        cancelPendingAutosave()
        performSave(completion: completion)
    }

    func cancelPendingAutosave() {
        debounceToken?.cancel()
        debounceToken = nil
    }

    /// Offscreen thumbnail render for an opened document when the cached
    /// thumbnail is missing or stale.
    func refreshThumbnailAfterOpen() {
        let generation = readGeneration()
        let thumbnailURL = meta.thumbnailURL(in: libraryRoot)
        guard !meta.thumbnailIsValid || !fileSystem.exists(thumbnailURL) else { return }
        let bounds = readBounds() ?? RectRef(x: 0, y: 0, w: 0, h: 0)
        let png = renderThumbnail(bounds, generation)
        do {
            try io.executeAndWait { [fileSystem] in
                try fileSystem.createDirectory(at: thumbnailURL.deletingLastPathComponent())
                try fileSystem.write(png, to: thumbnailURL)
            }
            meta.generation = generation
            meta.thumbnailGeneration = generation
            notifyObservers()
        } catch {
            lastErrorKey = errorKey(error)
            lastErrorStatus = errorStatus(error)
            notifyObservers()
        }
    }

    // MARK: - Save

    private func scheduleAutosave() {
        debounceToken?.cancel()
        debounceToken = scheduler.schedule(after: Self.autosaveDebounce) { [weak self] in
            guard let self else { return }
            self.debounceToken = nil
            guard self.state == .dirty || self.state == .failed else { return }
            self.performSave(completion: nil)
        }
    }

    private func performSave(completion: ((Result<Void, Error>) -> Void)?) {
        if isSaving {
            pendingDirtyWhileSaving = true
            return
        }
        isSaving = true
        state = .saving
        lastErrorKey = nil
        lastErrorStatus = nil
        notifyObservers()

        let generation = readGeneration()
        let bounds = readBounds() ?? RectRef(x: 0, y: 0, w: 0, h: 0)
        let documentBytes: [UInt8]
        let replica: DocumentReplica
        let thumbnailPNG: Data
        let replicaData: Data
        do {
            // `ff_doc_save`/`ff_doc_replica` stay on the owner thread.
            documentBytes = try encodeDocument()
            replica = try readReplica()
            // Offscreen thumbnail render happens on the owner thread; the PNG
            // write goes off-main below.
            thumbnailPNG = renderThumbnail(bounds, generation)
            replicaData = try replica.jsonData()
        } catch {
            failSave(error, completion: completion)
            return
        }

        let snapshot = meta
        let documentURL = snapshot.documentFileURL(in: libraryRoot)
        let replicaURL = snapshot.replicaURL(in: libraryRoot)
        let thumbnailURL = snapshot.thumbnailURL(in: libraryRoot)
        let fileSystem = self.fileSystem

        io.execute({
            try fileSystem.createDirectory(at: documentURL.deletingLastPathComponent())
            try fileSystem.createDirectory(at: thumbnailURL.deletingLastPathComponent())
            let tempURL = try fileSystem.makeTemporaryURL(in: documentURL.deletingLastPathComponent())
            do {
                try fileSystem.write(Data(documentBytes), to: tempURL)
                try fileSystem.fsync(tempURL)
                try fileSystem.rename(tempURL, to: documentURL)
            } catch {
                try? fileSystem.remove(tempURL)
                throw error
            }
            try fileSystem.write(replicaData, to: replicaURL)
            try fileSystem.write(thumbnailPNG, to: thumbnailURL)
        }, completion: { [weak self] result in
            self?.deliverOnOwner {
                self?.finishSave(result, generation: generation, completion: completion)
            }
        })
    }

    private func finishSave(
        _ result: Result<Void, Error>,
        generation: UInt64,
        completion: ((Result<Void, Error>) -> Void)?
    ) {
        isSaving = false
        switch result {
        case .success:
            saveCount += 1
            let savedAt = Date(timeIntervalSince1970: scheduler.now)
            lastSavedAt = savedAt
            meta.markSaved(generation: generation, modifiedAt: savedAt)
            let currentGeneration = readGeneration()
            meta.generation = currentGeneration
            if meta.thumbnailGeneration != currentGeneration {
                // The thumbnail bytes belong to the saved generation; a
                // mutation during save invalidates them again.
                meta.thumbnailGeneration = nil
            }
            if pendingDirtyWhileSaving || currentGeneration != generation {
                pendingDirtyWhileSaving = false
                state = .dirty
                scheduleAutosave()
            } else {
                state = .clean
            }
            lastErrorKey = nil
            lastErrorStatus = nil
            notifyObservers()
            completion?(.success(()))
        case .failure(let error):
            failSave(error, completion: completion)
        }
    }

    private func failSave(
        _ error: Error,
        completion: ((Result<Void, Error>) -> Void)?
    ) {
        isSaving = false
        pendingDirtyWhileSaving = false
        state = .failed
        lastErrorKey = errorKey(error)
        lastErrorStatus = errorStatus(error)
        notifyObservers()
        completion?(.failure(error))
    }

    private func notifyObservers() {
        let snapshot = observers
        for observer in snapshot {
            observer(self)
        }
    }

    private func deliverOnOwner(_ work: @escaping () -> Void) {
        if Thread.isMainThread {
            work()
        } else {
            DispatchQueue.main.async(execute: work)
        }
    }
}
