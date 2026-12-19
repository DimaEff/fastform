import Combine
import Foundation

/// Default filesystem roots for the M4 library.
enum LibraryPaths {
    /// The app container root under which `Documents/…` lives.
    static func defaultRoot() -> URL {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
    }
}

/// Document open/create/clone seam used by the library presenter
/// (`design/48 §1.10`, `§2.6`, `§2.13`). The default engine calls the C ABI
/// through `Shared/FFI`; tests can substitute failures.
protocol LibraryDocumentEngine: AnyObject {
    func makeEmptyDocument(id: DocumentId) throws -> FastForm
    func openDocument(
        bytes: [UInt8],
        replica: DocumentReplica?,
        id: DocumentId
    ) throws -> FastForm
    func cloneDocument(_ bridge: FastForm, newId: DocumentId) throws -> FastForm
}

/// Production engine: `ff_doc_new`, `ff_doc_create_ex`, `ff_doc_clone`.
final class FfLibraryDocumentEngine: LibraryDocumentEngine {
    func makeEmptyDocument(id: DocumentId) throws -> FastForm {
        try FastForm(documentId: id.uuid, actor: 1, nextSeq: 1, nextOp: 2)
    }

    func openDocument(
        bytes: [UInt8],
        replica: DocumentReplica?,
        id: DocumentId
    ) throws -> FastForm {
        let raw = replica.map { value -> FfReplica in
            var raw = FfReplica()
            raw.actor = value.actor
            raw.next_seq = value.nextSeq
            raw.next_op = value.nextOp
            return raw
        }
        return try FastForm.open(bytes: bytes, replica: raw, documentId: id.uuid)
    }

    func cloneDocument(_ bridge: FastForm, newId: DocumentId) throws -> FastForm {
        try bridge.clone(newDocumentId: newId.uuid)
    }
}

/// A live document opened/created/duplicated by the library.
struct OpenedDocument {
    let meta: DocumentMeta
    let bridge: FastForm
    let session: DocumentSession
    /// `warning.replica_missing` when no sidecar was found on open.
    let warningKey: I18nKey?
}

/// Library list, Recent ordering, copy-on-open, clone-based duplicate,
/// rename/delete and localized open errors (`plan/59` Task 18,
/// `design/48 §2.6`, `§2.13`).
final class LibraryPresenter: ObservableObject {
    let root: URL

    @Published private(set) var items: [DocumentMeta] = []
    @Published private(set) var lastErrorKey: I18nKey?
    @Published private(set) var lastErrorStatus: Int32?
    @Published private(set) var pendingDialog: DialogId?
    @Published private(set) var pendingDelete: DocumentMeta?

    private let engine: LibraryDocumentEngine
    private let fileSystem: DocumentFileSystem
    private let io: DocumentIOExecutor
    private let scheduler: DocumentScheduling
    private let errorKey: (Error) -> I18nKey
    private let errorStatus: (Error) -> Int32?

    private var metadataById: [DocumentId: DocumentMeta] = [:]

    init(
        root: URL,
        engine: LibraryDocumentEngine = FfLibraryDocumentEngine(),
        fileSystem: DocumentFileSystem = LocalDocumentFileSystem(),
        io: DocumentIOExecutor = DispatchDocumentIOExecutor(),
        scheduler: DocumentScheduling = DispatchDocumentScheduler(),
        errorKey: @escaping (Error) -> I18nKey = {
            ($0 as? FastFormError)?.key ?? "error.internal"
        },
        errorStatus: @escaping (Error) -> Int32? = {
            ($0 as? FastFormError)?.status
        }
    ) {
        self.root = root
        self.engine = engine
        self.fileSystem = fileSystem
        self.io = io
        self.scheduler = scheduler
        self.errorKey = errorKey
        self.errorStatus = errorStatus
        reload()
    }

    /// Library entries sorted by `modified desc`; the source of truth.
    var recent: [DocumentMeta] {
        Array(items.prefix(DocumentMeta.maxRecent))
    }

    var isEmpty: Bool {
        items.isEmpty
    }

    private func dateNow() -> Date {
        Date(timeIntervalSince1970: scheduler.now)
    }

    // MARK: - Library scan

    /// Rescans `Documents/`; Recent is always a prefix of the sorted list.
    func reload() {
        let documentsDirectory = DocumentMeta.documentsDirectory(in: root)
        guard fileSystem.exists(documentsDirectory),
              fileSystem.isDirectory(at: documentsDirectory)
        else {
            items = []
            return
        }
        let entries = (try? fileSystem.contents(of: documentsDirectory)) ?? []
        var scanned: [DocumentId: DocumentMeta] = [:]
        for entry in entries {
            let name = entry.lastPathComponent
            if name == DocumentMeta.thumbnailsDirectoryName { continue }
            guard fileSystem.isDirectory(at: entry),
                  let id = DocumentId(rawValue: name)
            else {
                continue
            }
            let files = ((try? fileSystem.contents(of: entry)) ?? [])
                .filter { $0.pathExtension == DocumentMeta.fileExtension }
                .sorted { $0.lastPathComponent < $1.lastPathComponent }
            guard let file = files.first else { continue }
            let displayName = DocumentMeta.sanitizedDisplayName(
                file.deletingPathExtension().lastPathComponent
            )
            let diskDate = (try? fileSystem.modificationDate(file))
                ?? Date(timeIntervalSince1970: 0)
            let thumbnailExists = fileSystem.exists(
                DocumentMeta.thumbnailURL(in: root, id: id)
            )
            if var cached = metadataById[id] {
                cached.displayName = displayName
                scanned[id] = cached
            } else {
                scanned[id] = DocumentMeta(
                    id: id,
                    displayName: displayName,
                    modifiedAt: diskDate,
                    generation: 0,
                    thumbnailGeneration: thumbnailExists ? 0 : nil
                )
            }
        }
        metadataById = scanned
        items = DocumentMeta.sortedModifiedDesc(Array(scanned.values))
    }

    // MARK: - Sessions

    /// Builds the save session for `bridge`; all FFI calls run on the owner
    /// thread and all file I/O goes through the injected executor.
    func makeSession(meta: DocumentMeta, bridge: FastForm) -> DocumentSession {
        var initial = meta
        initial.generation = bridge.generation
        if initial.thumbnailGeneration != nil,
           initial.thumbnailGeneration != bridge.generation {
            initial.thumbnailGeneration = nil
        }
        let session = DocumentSession(
            meta: initial,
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
            errorKey: errorKey,
            errorStatus: errorStatus
        )
        session.observe { [weak self] observed in
            guard let self else { return }
            self.metadataById[observed.meta.id] = observed.meta
            if observed.state == .clean,
               self.fileSystem.exists(observed.meta.documentFileURL(in: self.root)) {
                self.reload()
            } else if let index = self.items.firstIndex(where: { $0.id == observed.meta.id }) {
                self.items[index] = observed.meta
                self.items = DocumentMeta.sortedModifiedDesc(self.items)
            }
        }
        return session
    }

    private func replica(of bridge: FastForm) throws -> DocumentReplica {
        let raw = try bridge.replicaValue()
        return DocumentReplica(
            actor: raw.actor,
            nextSeq: raw.next_seq,
            nextOp: raw.next_op
        )
    }

    // MARK: - New

    /// Creates an empty `FfDoc` and its session; no file exists until the
    /// first mutation is autosaved (`design/48 §2.6`).
    func newDocument(
        displayName: String = DocumentMeta.defaultDisplayName
    ) throws -> OpenedDocument {
        let id = DocumentId()
        let bridge = try engine.makeEmptyDocument(id: id)
        let meta = DocumentMeta(
            id: id,
            displayName: displayName,
            modifiedAt: dateNow(),
            generation: bridge.generation,
            thumbnailGeneration: nil
        )
        metadataById[id] = meta
        let session = makeSession(meta: meta, bridge: bridge)
        return OpenedDocument(
            meta: session.meta,
            bridge: bridge,
            session: session,
            warningKey: nil
        )
    }

    // MARK: - Open

    /// Opens an external `.fastform`, copying it into the library
    /// (`Documents/<DocumentId>/<name>.fastform`) and writing its sidecar and
    /// thumbnail (`design/48 §2.6`, `§2.13`).
    func openExternal(url: URL) -> OpenedDocument? {
        dismissDialog()
        let read: (bytes: [UInt8], replica: DocumentReplica?, warning: I18nKey?)
        do {
            read = try io.executeAndWait { [fileSystem] in
                let data = try fileSystem.read(url)
                let sidecarURL = url.deletingLastPathComponent()
                    .appendingPathComponent(DocumentMeta.replicaFileName)
                if fileSystem.exists(sidecarURL),
                   let sidecar = try? fileSystem.read(sidecarURL),
                   let replica = try? DocumentReplica.decode(sidecar) {
                    return (Array(data), replica, nil)
                }
                return (Array(data), nil, "warning.replica_missing")
            }
        } catch {
            reportOpenError(error)
            return nil
        }

        let id = DocumentId()
        let bridge: FastForm
        do {
            bridge = try engine.openDocument(bytes: read.bytes, replica: read.replica, id: id)
        } catch {
            reportOpenError(error)
            return nil
        }

        var meta = DocumentMeta(
            id: id,
            displayName: url.deletingPathExtension().lastPathComponent,
            modifiedAt: dateNow(),
            generation: bridge.generation,
            thumbnailGeneration: nil
        )
        do {
            let replicaData = try replica(of: bridge).jsonData()
            let bounds = (try? bridge.bounds()) ?? RectRef(x: 0, y: 0, w: 0, h: 0)
            let thumbnail = ThumbnailRenderer.render(
                bounds: bounds,
                generation: bridge.generation
            )
            let documentURL = meta.documentFileURL(in: root)
            let replicaURL = meta.replicaURL(in: root)
            let thumbnailURL = meta.thumbnailURL(in: root)
            try io.executeAndWait { [fileSystem] in
                try fileSystem.createDirectory(at: documentURL.deletingLastPathComponent())
                try fileSystem.createDirectory(at: thumbnailURL.deletingLastPathComponent())
                try fileSystem.write(Data(read.bytes), to: documentURL)
                try fileSystem.write(replicaData, to: replicaURL)
                try fileSystem.write(thumbnail, to: thumbnailURL)
            }
        } catch {
            reportOpenError(error)
            return nil
        }
        meta.thumbnailGeneration = bridge.generation
        metadataById[id] = meta
        let session = makeSession(meta: meta, bridge: bridge)
        reload()
        return OpenedDocument(
            meta: session.meta,
            bridge: bridge,
            session: session,
            warningKey: read.warning
        )
    }

    /// Opens a document already in the library, reading its `.fastform` and
    /// adjacent `replica.json` off-main before `ff_doc_create_ex`
    /// (`design/48 §2.13`).
    func openLibraryDocument(_ meta: DocumentMeta) -> OpenedDocument? {
        dismissDialog()
        let documentURL = meta.documentFileURL(in: root)
        let replicaURL = meta.replicaURL(in: root)
        let read: (bytes: [UInt8], replica: DocumentReplica?, warning: I18nKey?)
        do {
            read = try io.executeAndWait { [fileSystem] in
                let data = try fileSystem.read(documentURL)
                if fileSystem.exists(replicaURL),
                   let sidecar = try? fileSystem.read(replicaURL),
                   let replica = try? DocumentReplica.decode(sidecar) {
                    return (Array(data), replica, nil)
                }
                return (Array(data), nil, "warning.replica_missing")
            }
        } catch {
            reportOpenError(error)
            return nil
        }

        let bridge: FastForm
        do {
            bridge = try engine.openDocument(
                bytes: read.bytes,
                replica: read.replica,
                id: meta.id
            )
        } catch {
            reportOpenError(error)
            return nil
        }

        var next = meta
        next.displayName = DocumentMeta.sanitizedDisplayName(meta.displayName)
        next.generation = bridge.generation
        if next.thumbnailGeneration != nil,
           next.thumbnailGeneration != bridge.generation {
            next.thumbnailGeneration = nil
        }
        metadataById[next.id] = next
        let session = makeSession(meta: next, bridge: bridge)
        session.refreshThumbnailAfterOpen()
        reload()
        return OpenedDocument(
            meta: session.meta,
            bridge: bridge,
            session: session,
            warningKey: read.warning
        )
    }

    // MARK: - Duplicate

    /// Duplicates through `ff_doc_clone` with a new `DocumentId` and fresh
    /// replica, writing the copy and thumbnail for the new id
    /// (`design/48 §1.10`, `§2.6`).
    func duplicate(_ meta: DocumentMeta) -> OpenedDocument? {
        guard let source = openLibraryDocument(meta) else { return nil }
        let newId = DocumentId()
        let clone: FastForm
        do {
            clone = try engine.cloneDocument(source.bridge, newId: newId)
        } catch {
            reportOpenError(error)
            return nil
        }

        var duplicateMeta = DocumentMeta(
            id: newId,
            displayName: "\(meta.displayName) copy",
            modifiedAt: dateNow(),
            generation: clone.generation,
            thumbnailGeneration: nil
        )
        do {
            let bytes = try clone.saveDocument()
            let replicaData = try replica(of: clone).jsonData()
            let bounds = (try? clone.bounds()) ?? RectRef(x: 0, y: 0, w: 0, h: 0)
            let thumbnail = ThumbnailRenderer.render(
                bounds: bounds,
                generation: clone.generation
            )
            let documentURL = duplicateMeta.documentFileURL(in: root)
            let replicaURL = duplicateMeta.replicaURL(in: root)
            let thumbnailURL = duplicateMeta.thumbnailURL(in: root)
            try io.executeAndWait { [fileSystem] in
                try fileSystem.createDirectory(at: documentURL.deletingLastPathComponent())
                try fileSystem.createDirectory(at: thumbnailURL.deletingLastPathComponent())
                try fileSystem.write(Data(bytes), to: documentURL)
                try fileSystem.write(replicaData, to: replicaURL)
                try fileSystem.write(thumbnail, to: thumbnailURL)
            }
        } catch {
            reportOpenError(error)
            return nil
        }
        duplicateMeta.thumbnailGeneration = clone.generation
        metadataById[newId] = duplicateMeta
        let session = makeSession(meta: duplicateMeta, bridge: clone)
        reload()
        return OpenedDocument(
            meta: session.meta,
            bridge: clone,
            session: session,
            warningKey: nil
        )
    }

    // MARK: - Rename/delete

    @discardableResult
    func rename(_ meta: DocumentMeta, to newName: String) -> DocumentMeta? {
        dismissDialog()
        var updated = metadataById[meta.id] ?? meta
        updated.displayName = DocumentMeta.sanitizedDisplayName(newName)
        let oldURL = meta.documentFileURL(in: root)
        let newURL = updated.documentFileURL(in: root)
        if oldURL != newURL {
            do {
                try io.executeAndWait { [fileSystem] in
                    try fileSystem.rename(oldURL, to: newURL)
                }
            } catch {
                reportOpenError(error)
                return nil
            }
        }
        metadataById[updated.id] = updated
        reload()
        return metadataById[updated.id]
    }

    /// Shows the delete confirmation; nothing is removed yet.
    func requestDelete(_ meta: DocumentMeta) {
        pendingDelete = meta
    }

    func cancelDelete() {
        pendingDelete = nil
    }

    /// Confirms deletion: removes the board directory and its thumbnail
    /// (`design/48 §2.6`).
    @discardableResult
    func confirmDelete() -> Bool {
        guard let meta = pendingDelete else { return false }
        pendingDelete = nil
        do {
            let directory = meta.documentDirectoryURL(in: root)
            let thumbnail = meta.thumbnailURL(in: root)
            try io.executeAndWait { [fileSystem] in
                if fileSystem.exists(directory) {
                    try fileSystem.remove(directory)
                }
                if fileSystem.exists(thumbnail) {
                    try fileSystem.remove(thumbnail)
                }
            }
        } catch {
            reportOpenError(error)
            return false
        }
        metadataById.removeValue(forKey: meta.id)
        reload()
        return true
    }

    // MARK: - Thumbnails

    /// The current thumbnail URL, or nil when the generation invalidated it
    /// or the file is missing.
    func thumbnailURL(for meta: DocumentMeta) -> URL? {
        let current = metadataById[meta.id] ?? meta
        let url = current.thumbnailURL(in: root)
        guard current.thumbnailIsValid, fileSystem.exists(url) else { return nil }
        return url
    }

    // MARK: - Errors

    func dismissDialog() {
        pendingDialog = nil
        lastErrorKey = nil
        lastErrorStatus = nil
    }

    private func reportOpenError(_ error: Error) {
        if let ffi = error as? FastFormError {
            lastErrorStatus = ffi.status
            let key = ffi.key
            lastErrorKey = key.isEmpty ? errorKey(error) : key
        } else {
            lastErrorStatus = errorStatus(error)
            lastErrorKey = errorKey(error)
        }
        pendingDialog = .error
    }
}
