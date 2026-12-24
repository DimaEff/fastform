import Combine
import Foundation

/// The canvas screen's state owner (`design/48 §3.6`, `§6.1`,
/// `plan/59` Task 13).
///
/// The presenter owns the document bridge, scene sync, camera, input policy
/// and per-document camera persistence. `CanvasScreen` composes slots and
/// `MetalCanvasView` is the dumb rendering surface; no document mutation
/// happens in the SwiftUI view layer.
final class CanvasPresenter: ObservableObject {
    private(set) var bridge: FastForm?
    private(set) var editing: DocumentEditingAdapter?
    private var sceneSync: SceneSync?
    private let cameraStore: UserDefaults
    /// System undo bridge (`design/48 §2.12`); cleared on open/switch.
    let undoManager: UndoManager
    /// Process acceptance harness; `.inactive` in normal runs.
    let acceptance: AcceptanceHarness
    /// App-shell document-session lifecycle hooks (`design/50 §11.2`).
    var onDocumentSessionOpened: ((@escaping () -> Bool) -> Void)?
    var onDocumentSessionClosed: (() -> Void)?

    private(set) var documentRef: String
    @Published private(set) var camera: Camera = Camera()
    private(set) var inputPolicy: InputPolicy
    private(set) var viewSize: CanvasSize = .zero
    private(set) var contentInsets: CanvasInsets = .zero

    /// Selection state mirrored from the `SelectionControlling` presenter
    /// composed by the screen (`plan/59` Task 15).
    @Published private(set) var selectionModel: SelectionModel = .empty
    @Published private(set) var selectionPreview: SelectionPreview = .empty
    @Published private(set) var selectionMode: SelectionMode = .tap
    /// Eraser preview and session state mirrored from `EraserControlling`
    /// (`plan/59` Task 16).
    @Published private(set) var eraserPreview: EraserPreview = .empty
    @Published private(set) var eraserHighlightBounds: [RectRef] = []
    @Published private(set) var toolSessionActive = false
    /// Confirmation/error dialog requested by a selection or eraser command.
    @Published private(set) var pendingDialog: DialogId?
    @Published private(set) var lastDialogKey: String?
    @Published private(set) var activeTool: ToolId = .brush
    /// Placeholder shown for a missing-brush stroke; the committed frame
    /// stays alive (`plan/59` Task 17, `design/48 §4.1`).
    @Published private(set) var strokePlaceholderKey: I18nKey?
    /// Pencil prediction preference mirrored from Settings (default On).
    @Published private(set) var predictionEnabled = true
    private var previewScratch: StrokePreviewScratch?

    /// The screen-created selection presenter bridged through the Entities
    /// protocol so Features/Drawing never depends on Features/Tools.
    var selectionControl: SelectionControlling?
    /// The screen-created eraser presenter bridged the same way.
    var eraserControl: EraserControlling?
    /// The screen-created brush presenter bridged the same way.
    var brushControl: BrushControlling?
    /// Presence camera-follow hook (`design/48 §5`); any local input stops
    /// following and returns to the local viewport.
    let cameraFollower = CameraFollower()

    @Published private(set) var strokeCount: Int = 0
    @Published private(set) var generation: UInt64 = 0
    @Published private(set) var canUndo = false
    @Published private(set) var canRedo = false
    /// The neutral `ff_doc_history` snapshot (`design/48 §2.12`).
    @Published private(set) var history: HistoryState = .empty
    /// The document save state mirrored from `DocumentSession`
    /// (`design/48 §2.13`).
    @Published private(set) var saveState: SaveState = .clean
    /// True while the open document has no objects (empty-state surface).
    @Published private(set) var documentEmpty = true
    /// Undo/redo are disabled while an active tool session borrows the
    /// document (`design/48 §2.12`); `ff_doc_undo`/`redo` would return
    /// `Protocol` until the session ends.
    var undoEnabled: Bool { history.canUndo && !toolSessionActive }
    var redoEnabled: Bool { history.canRedo && !toolSessionActive }
    @Published private(set) var zoomPercent: Int = 100
    /// Recovery read-only mode (`plan/59` Task 19, `design/48 §1.7`, D5(a)):
    /// apply/edit/tool mutations are rejected before reaching the document.
    @Published private(set) var isReadOnly = false
    /// The report that put the screen in read-only recovery, if any.
    @Published private(set) var recoveryDocument: BootReportDocument?

    private var documentSession: DocumentSession?
    private var didOpen = false
    private var requestRenderHandler: (() -> Void)?
    /// Settings owner bridged only through the shared `InputPolicyOwning`
    /// contract so Features/Drawing never depends on Features/Settings.
    private var settings: InputPolicyOwning?
    /// Notifies the platform layer when the effective policy changes.
    var onInputPolicyChanged: ((InputPolicy) -> Void)?

    init(
        bridge: FastForm? = nil,
        cameraStore: UserDefaults = .standard,
        target: InputTarget = .current,
        prefersPencilOnlyDrawing: Bool = InputPolicy.systemPrefersPencilOnlyDrawing(),
        undoManager: UndoManager = UndoManager(),
        acceptance: AcceptanceHarness = .inactive,
        onDocumentSessionOpened: ((@escaping () -> Bool) -> Void)? = nil,
        onDocumentSessionClosed: (() -> Void)? = nil
    ) {
        let resolvedBridge: FastForm?
        if let bridge {
            resolvedBridge = bridge
        } else {
            resolvedBridge = try? FastForm()
        }
        self.bridge = resolvedBridge
        self.cameraStore = cameraStore
        self.undoManager = undoManager
        self.acceptance = acceptance
        self.onDocumentSessionOpened = onDocumentSessionOpened
        self.onDocumentSessionClosed = onDocumentSessionClosed
        self.documentRef = resolvedBridge?.documentID ?? "untitled"
        self.sceneSync = resolvedBridge.map { SceneSync(source: $0) }
        self.editing = resolvedBridge.map {
            DocumentEditingAdapter(bridge: $0, acceptance: acceptance)
        }
        let state = Self.loadInputState(from: cameraStore)
        self.inputPolicy = InputPolicy(
            target: target,
            state: state,
            prefersPencilOnlyDrawing: prefersPencilOnlyDrawing
        )
        self.camera = Camera()
        refreshDocumentState()
    }

    // MARK: - Document lifecycle

    /// Switches to another document (open/new/duplicate). Clears all host
    /// undo actions so the previous document's undo cannot fire
    /// (`design/48 §2.12`).
    func openDocument(_ newBridge: FastForm) {
        noteLocalInput()
        selectionControl?.cancel()
        selectionControl = nil
        selectionModel = .empty
        selectionPreview = .empty
        eraserControl?.cancel()
        eraserControl = nil
        eraserPreview = .empty
        eraserHighlightBounds = []
        toolSessionActive = false
        pendingDialog = nil
        lastDialogKey = nil
        strokePlaceholderKey = nil
        previewScratch?.reset()
        previewScratch = nil

        undoManager.removeAllActions()
        if documentSession != nil {
            documentSession?.cancelPendingAutosave()
            documentSession = nil
            onDocumentSessionClosed?()
        }
        saveState = .clean
        bridge = newBridge
        editing = DocumentEditingAdapter(bridge: newBridge, acceptance: acceptance)
        editing?.setReadOnly(isReadOnly)
        sceneSync = SceneSync(source: newBridge)
        documentRef = newBridge.documentID
        didOpen = false
        camera = Camera()
        history = .empty
        canUndo = false
        canRedo = false
        if viewSize.width > 0, viewSize.height > 0 {
            updateViewport(size: viewSize, insets: contentInsets)
        }
        refreshDocumentState()
        requestRender()
    }

    /// Attaches the save session owned by the library/screen for the current
    /// document and mirrors its state into `saveState`.
    func attach(documentSession session: DocumentSession) {
        if let previous = documentSession, previous !== session {
            previous.cancelPendingAutosave()
            onDocumentSessionClosed?()
        }
        documentSession = session
        saveState = session.state
        session.observe { [weak self] observed in
            guard let self else { return }
            self.saveState = observed.state
        }
        onDocumentSessionOpened? { [weak self] in
            self?.saveForLifecycle() ?? true
        }
    }

    /// Synchronous save used by the crash lifecycle on background/terminate.
    @discardableResult
    func saveForLifecycle() -> Bool {
        guard let documentSession else { return true }
        return documentSession.saveForLifecycle()
    }

    /// Saves immediately (host `document.save` command).
    func saveDocument() {
        noteLocalInput()
        documentSession?.saveNow()
    }

    /// Backgrounding saves immediately without waiting for the 2 s debounce.
    func applicationDidEnterBackground() {
        documentSession?.applicationDidEnterBackground()
    }

    // MARK: - Recovery read-only

    /// Enters read-only recovery from a decoded boot report
    /// (`design/48 §1.7`, `§2.7`, D5(a)). The document adapter, presenter
    /// guards and tool sessions reject every mutation.
    func enterReadOnly(document: BootReportDocument) {
        noteLocalInput()
        recoveryDocument = document
        isReadOnly = true
        editing?.setReadOnly(true)
        selectionControl?.cancel()
        selectionControl = nil
        selectionModel = .empty
        selectionPreview = .empty
        eraserControl?.cancel()
        eraserControl = nil
        eraserPreview = .empty
        eraserHighlightBounds = []
        toolSessionActive = false
        pendingDialog = nil
        undoManager.removeAllActions()
    }

    // MARK: - Wiring

    func setRequestRender(_ handler: @escaping () -> Void) {
        requestRenderHandler = handler
    }

    func updateContentInsets(_ insets: CanvasInsets) {
        contentInsets = insets
    }

    /// Called from the canvas view's layout: first open restores a saved
    /// camera or runs Fit; later size changes are rotations that preserve the
    /// center and clamp the zoom.
    func updateViewport(size: CanvasSize, insets: CanvasInsets) {
        guard size.width > 0, size.height > 0 else { return }
        let previousSize = viewSize
        viewSize = size
        contentInsets = insets

        if !didOpen {
            let saved = loadSavedCamera()
            var bounds: RectRef?
            if let bridge, let value = try? bridge.bounds() {
                bounds = value
            }
            let viewport = CanvasViewport(size: size, contentInsets: insets)
            camera = Camera.onOpen(saved: saved, bounds: bounds, viewport: viewport)
            didOpen = true
            persistCamera()
        } else if previousSize != size {
            camera = camera.rotated(to: size)
            persistCamera()
        }
        updateZoomPercent()
    }

    // MARK: - Scene

    /// Syncs the committed scene for the document-space viewport; returns
    /// `nil` when neither the generation nor the viewport changed.
    func syncScene(viewport: RectRef) -> CanvasSceneUpdate? {
        guard let sceneSync else { return nil }
        do {
            guard let update = try sceneSync.sync(viewport: viewport) else {
                return nil
            }
            refreshDocumentState()
            return update
        } catch {
            print("canvas: scene sync failed: \(error)")
            return nil
        }
    }

    /// Builds the selection preview sub-frame without mutating the document.
    func selectionFrame(ids: [ObjIdRef]) -> CanvasFrame? {
        guard let sceneSync else { return nil }
        return try? sceneSync.selectionFrame(ids: ids)
    }

    // MARK: - Camera

    func pan(by delta: Vec2) {
        noteLocalInput()
        camera.pan(byViewDelta: delta)
        persistCamera()
        requestRender()
    }

    func zoom(by factor: Float, anchor: Vec2) {
        noteLocalInput()
        camera.zoom(by: factor, around: anchor, viewSize: viewSize)
        updateZoomPercent()
        persistCamera()
        requestRender()
    }

    /// Runs Fit on demand (toolbar/menu).
    func fit() {
        noteLocalInput()
        guard viewSize.width > 0, viewSize.height > 0 else { return }
        var bounds: RectRef?
        if let bridge, let value = try? bridge.bounds() {
            bounds = value
        }
        let viewport = CanvasViewport(size: viewSize, contentInsets: contentInsets)
        camera = Camera.fit(bounds: bounds, viewport: viewport)
        updateZoomPercent()
        persistCamera()
        requestRender()
    }

    private func updateZoomPercent() {
        zoomPercent = Int((camera.zoom * 100).rounded())
    }

    // MARK: - Document commands

    func undo() {
        noteLocalInput()
        guard !isReadOnly, !toolSessionActive, let bridge else { return }
        do {
            try bridge.undo()
            documentDidMutate(registerUndo: false)
        } catch {
            print("canvas: undo failed: \(error)")
        }
    }

    func redo() {
        noteLocalInput()
        guard !isReadOnly, !toolSessionActive, let bridge else { return }
        do {
            try bridge.redo()
            documentDidMutate(registerUndo: false)
        } catch {
            print("canvas: redo failed: \(error)")
        }
    }

    /// System `UndoManager` path: undoes through `ff_doc_undo` on the owner
    /// thread and registers the matching redo action.
    private func performSystemUndo() {
        guard !isReadOnly, !toolSessionActive, let bridge, history.canUndo else { return }
        do {
            try bridge.undo()
            documentDidMutate(registerUndo: false)
            if history.canRedo {
                undoManager.registerUndo(withTarget: self) { target in
                    target.performSystemRedo()
                }
            }
        } catch {
            print("canvas: system undo failed: \(error)")
        }
    }

    private func performSystemRedo() {
        guard !isReadOnly, !toolSessionActive, let bridge, history.canRedo else { return }
        do {
            try bridge.redo()
            documentDidMutate(registerUndo: false)
            if history.canUndo {
                undoManager.registerUndo(withTarget: self) { target in
                    target.performSystemUndo()
                }
            }
        } catch {
            print("canvas: system redo failed: \(error)")
        }
    }

    func clear() {
        noteLocalInput()
        guard !isReadOnly, let bridge else { return }
        selectionControl?.cancel()
        selectionControl = nil
        selectionModel = .empty
        selectionPreview = .empty
        eraserControl?.cancel()
        eraserControl = nil
        eraserPreview = .empty
        eraserHighlightBounds = []
        toolSessionActive = false
        pendingDialog = nil
        lastDialogKey = nil
        undoManager.removeAllActions()
        previewScratch?.reset()
        previewScratch = nil
        if documentSession != nil {
            documentSession?.cancelPendingAutosave()
            documentSession = nil
            onDocumentSessionClosed?()
        }
        saveState = .clean
        do {
            try bridge.reset()
            sceneSync?.reset()
            documentRef = bridge.documentID
            didOpen = false
            camera = Camera()
            history = .empty
            updateViewport(size: viewSize, insets: contentInsets)
            refreshDocumentState()
            requestRender()
        } catch {
            print("canvas: clear failed: \(error)")
        }
    }

    // MARK: - Brush

    /// Wires the screen-owned brush presenter through the Entities protocol.
    ///
    /// The presenter owns the active `BrushParams` and the typed builder; the
    /// canvas only asks whether a stroke may start and with which params.
    func configureBrush(_ control: BrushControlling?) {
        brushControl = control
        strokePlaceholderKey = nil
    }

    /// The next stroke's start outcome: params for a mounted brush or a
    /// placeholder when the brush is missing/revoked.
    var brushStrokeStart: BrushStrokeStart {
        brushControl?.strokeStart
            ?? .placeholder(reasonKey: PanelPlaceholderKey.missingBrush)
    }

    /// Records the missing-brush placeholder without mutating the document;
    /// the committed frame stays alive.
    func noteStrokePlaceholder(_ key: I18nKey = PanelPlaceholderKey.missingBrush) {
        strokePlaceholderKey = key
    }

    // MARK: - Selection

    /// Wires the screen-owned selection presenter through the Entities
    /// protocol.
    func configureSelection(_ control: SelectionControlling?) {
        selectionControl = control
        syncSelectionState()
    }

    func syncSelectionState() {
        guard let control = selectionControl else { return }
        selectionModel = control.selection
        selectionPreview = control.preview
        selectionMode = control.mode
    }

    func setActiveTool(_ tool: ToolId) {
        noteLocalInput()
        activeTool = tool
    }

    func setSelectionMode(_ mode: SelectionMode) {
        noteLocalInput()
        selectionControl?.selectMode(mode)
        syncSelectionState()
    }

    func updateSelectionInput(_ kind: SelectionInputKind) {
        noteLocalInput()
        selectionControl?.updateInputKind(kind)
        syncSelectionState()
    }

    /// Begins a selection gesture; preview errors map to the error dialog
    /// and never mutate the document.
    func beginSelection(at point: PointRef, inputKind: SelectionInputKind? = nil) {
        noteLocalInput()
        guard !isReadOnly else { return }
        do {
            try selectionControl?.begin(at: point, inputKind: inputKind)
        } catch {
            handleSelectionError(error)
        }
        syncSelectionState()
    }

    @discardableResult
    func updateSelection(samples: [SlotSample]) -> SelectionPreview {
        noteLocalInput()
        guard !isReadOnly else { return selectionPreview }
        do {
            _ = try selectionControl?.update(samples: samples)
        } catch {
            handleSelectionError(error)
        }
        syncSelectionState()
        return selectionPreview
    }

    @discardableResult
    func endSelection() -> SelectionModel? {
        noteLocalInput()
        guard !isReadOnly else { return selectionModel }
        do {
            let model = try selectionControl?.end()
            syncSelectionState()
            requestRender()
            return model ?? selectionModel
        } catch {
            handleSelectionError(error)
            syncSelectionState()
            return nil
        }
    }

    func cancelSelection() {
        noteLocalInput()
        selectionControl?.cancel()
        syncSelectionState()
    }

    /// The handle hit only inside its 44×44 pt target; outside handles the
    /// overlay never intercepts canvas input.
    func selectionHandle(at point: PointRef) -> Handle? {
        SelectionOverlayPolicy.hitHandle(at: point, in: selectionModel)
    }

    func commitTransform(_ delta: TransformDelta, for model: SelectionModel? = nil) {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(
            selectionControl?.commitTransform(delta, for: model) ?? .ignored
        )
    }

    func groupSelection() {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(selectionControl?.group(nil) ?? .ignored)
    }

    func ungroupSelection() {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(selectionControl?.ungroup(nil) ?? .ignored)
    }

    func arrangeSelection(_ arrange: ArrangeIntent) {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(selectionControl?.arrange(arrange, ids: nil) ?? .ignored)
    }

    func requestDeleteSelection() {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(selectionControl?.requestDelete(ids: nil) ?? .ignored)
    }

    func confirmDeleteSelection() {
        noteLocalInput()
        guard !isReadOnly else { return }
        applySelectionOutcome(selectionControl?.confirmDelete() ?? .ignored)
    }

    func cancelDeleteSelection() {
        noteLocalInput()
        selectionControl?.cancelDelete()
        pendingDialog = nil
    }

    func dismissDialog() {
        noteLocalInput()
        pendingDialog = nil
    }

    private func applySelectionOutcome(_ outcome: SelectionEditOutcome) {
        switch outcome {
        case .applied:
            pendingDialog = nil
            lastDialogKey = nil
            refreshDocumentState()
            requestRender()
        case .confirmationRequired(let dialog):
            pendingDialog = dialog
        case .failed(let failure):
            pendingDialog = failure.dialog
            lastDialogKey = failure.key
        case .ignored:
            break
        }
        syncSelectionState()
    }

    private func handleSelectionError(_ error: Error) {
        let failure = SelectionFailure.from(error, operation: "selection")
        pendingDialog = failure.dialog
        lastDialogKey = failure.key
    }

    // MARK: - Eraser

    /// Wires the screen-owned eraser presenter through the Entities protocol.
    func configureEraser(_ control: EraserControlling?) {
        eraserControl = control
        syncEraserState()
    }

    func syncEraserState() {
        guard let control = eraserControl else {
            eraserPreview = .empty
            eraserHighlightBounds = []
            toolSessionActive = false
            return
        }
        eraserPreview = control.preview
        toolSessionActive = control.isSessionActive
        eraserHighlightBounds = control.preview.hitIDs.compactMap { id in
            guard let bridge, let info = try? bridge.objectInfo(id: id) else { return nil }
            return info.boundsWorld
        }
    }

    /// Begins one Pencil eraser gesture; preview errors map to the error
    /// dialog and never mutate the document.
    func beginEraser(at point: PointRef, inputKind: EraserInputKind = .pencil) {
        noteLocalInput()
        guard !isReadOnly else { return }
        do {
            try eraserControl?.begin(at: point, inputKind: inputKind)
        } catch {
            handleEraserError(error)
        }
        syncEraserState()
    }

    @discardableResult
    func updateEraser(samples: [SlotSample]) -> EraserPreview {
        noteLocalInput()
        guard !isReadOnly else { return eraserPreview }
        do {
            _ = try eraserControl?.update(samples: samples)
        } catch {
            handleEraserError(error)
        }
        syncEraserState()
        return eraserPreview
    }

    @discardableResult
    func endEraser() -> EraserCommit? {
        noteLocalInput()
        guard !isReadOnly else { return nil }
        do {
            let commit = try eraserControl?.end()
            syncEraserState()
            if let commit, commit.applied {
                documentDidMutate()
            }
            requestRender()
            return commit
        } catch {
            handleEraserError(error)
            syncEraserState()
            return nil
        }
    }

    func cancelEraser() {
        noteLocalInput()
        eraserControl?.cancel()
        syncEraserState()
        requestRender()
    }

    /// Finger long press opens the context menu without mutating the
    /// document; no eraser session starts.
    @discardableResult
    func fingerLongPress(at point: PointRef) -> ContextMenuRequest? {
        noteLocalInput()
        return eraserControl?.fingerLongPress(at: point)
    }

    private func handleEraserError(_ error: Error) {
        let failure = eraserControl?.failure(from: error, operation: "eraser")
            ?? EraserFailure(
                operation: "eraser",
                status: nil,
                key: "error.internal",
                dialog: .error
            )
        pendingDialog = failure.dialog
        lastDialogKey = failure.key
    }

    /// Applies one semantic edit through `DocumentEditingAdapter`.
    @discardableResult
    func applyEdit(_ intent: EditIntent) -> EditReceipt? {
        noteLocalInput()
        guard !isReadOnly, let editing else { return nil }
        do {
            let receipt = try editing.apply(intent)
            documentDidMutate()
            return receipt
        } catch {
            print("canvas: edit failed: \(error)")
            return nil
        }
    }

    func documentDidMutate(registerUndo: Bool = true) {
        noteLocalInput()
        guard !isReadOnly else { return }
        documentSession?.markMutated()
        refreshDocumentState()
        if registerUndo, !toolSessionActive, history.canUndo {
            undoManager.registerUndo(withTarget: self) { target in
                target.performSystemUndo()
            }
        }
        requestRender()
    }

    func refreshDocumentState() {
        guard let bridge else {
            strokeCount = 0
            generation = 0
            canUndo = false
            canRedo = false
            history = .empty
            documentEmpty = true
            return
        }
        strokeCount = bridge.objectCount
        generation = bridge.generation
        documentEmpty = bridge.objectCount == 0
        if let snapshot = try? bridge.historyState() {
            history = snapshot
            canUndo = snapshot.canUndo
            canRedo = snapshot.canRedo
        } else {
            history = .empty
            canUndo = false
            canRedo = false
        }
    }

    // MARK: - Input policy

    /// Binds Settings' draw-with-finger policy to the canvas without
    /// Features/Drawing referencing Features/Settings (`InputPolicyOwning`
    /// lives in Shared/Contracts).
    func configureSettings(_ settings: InputPolicyOwning) {
        self.settings = settings
        inputPolicy = settings.inputPolicy
        predictionEnabled = settings.predictionEnabled
        settings.onInputPolicyChange = { [weak self] state in
            self?.applyInputPolicyState(state)
        }
        onInputPolicyChanged?(inputPolicy)
    }

    /// Stores the policy state produced by `GestureRouter` (first-Pencil
    /// latch or manual override) so it persists across launches.
    func applyInputPolicyState(_ state: InputPolicyState) {
        let policy = InputPolicy(
            target: inputPolicy.target,
            state: state,
            prefersPencilOnlyDrawing: inputPolicy.prefersPencilOnlyDrawing
        )
        inputPolicy = policy
        cameraStore.set(state.pencilSeen, forKey: InputPolicyKeys.pencilSeen)
        cameraStore.set(state.manualOverride, forKey: InputPolicyKeys.manualOverride)
        cameraStore.set(state.drawWithFinger, forKey: InputPolicyKeys.drawWithFinger)
        settings?.adoptInputState(state)
        onInputPolicyChanged?(policy)
    }

    private static func loadInputState(from defaults: UserDefaults) -> InputPolicyState {
        InputPolicyState(
            pencilSeen: defaults.bool(forKey: InputPolicyKeys.pencilSeen),
            manualOverride: defaults.bool(forKey: InputPolicyKeys.manualOverride),
            drawWithFinger: defaults.bool(forKey: InputPolicyKeys.drawWithFinger)
        )
    }

    // MARK: - Pencil prediction

    /// Enables/disables the scratch prediction preview (Settings toggle).
    func setPredictionEnabled(_ enabled: Bool) {
        predictionEnabled = enabled
        if !enabled {
            previewScratch?.reset()
        }
    }

    /// One-frame scratch preview of delivered samples plus a sanitized
    /// predicted tail (`design/50 §9.1`). The scratch handle is never finished
    /// or applied; the document is untouched.
    func previewFrame(
        common: BuiltBrushParams,
        seed: UInt64,
        delivered: [SlotSample],
        tail: [SlotSample]
    ) -> CanvasFrame? {
        guard predictionEnabled, let bridge else { return nil }
        if previewScratch == nil {
            previewScratch = StrokePreviewScratch(
                bridge: bridge,
                acceptance: acceptance
            )
        }
        return try? previewScratch?.preview(
            common: common,
            seed: seed,
            delivered: delivered,
            tail: tail
        )
    }

    // MARK: - Camera persistence

    private func cameraKey(_ suffix: String) -> String {
        "canvas.camera.\(documentRef).\(suffix)"
    }

    private func loadSavedCamera() -> Camera? {
        guard cameraStore.object(forKey: cameraKey("zoom")) != nil else {
            return nil
        }
        let center = Vec2(
            x: Float(cameraStore.double(forKey: cameraKey("cx"))),
            y: Float(cameraStore.double(forKey: cameraKey("cy")))
        )
        let zoom = Float(cameraStore.double(forKey: cameraKey("zoom")))
        return Camera(persistedCenter: center, persistedZoom: zoom)
    }

    private func persistCamera() {
        cameraStore.set(Double(camera.center.x), forKey: cameraKey("cx"))
        cameraStore.set(Double(camera.center.y), forKey: cameraKey("cy"))
        cameraStore.set(Double(camera.zoom), forKey: cameraKey("zoom"))
    }

    /// Local canvas input stops presence camera follow (`design/48 §5`).
    private func noteLocalInput() {
        cameraFollower.noteLocalInput()
    }

    private func requestRender() {
        requestRenderHandler?()
    }
}
