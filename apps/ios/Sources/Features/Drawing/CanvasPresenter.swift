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
    let bridge: FastForm?
    private let editing: DocumentEditingAdapter?
    private let sceneSync: SceneSync?
    private let cameraStore: UserDefaults

    private(set) var documentRef: String
    private(set) var camera: Camera = Camera()
    private(set) var inputPolicy: InputPolicy
    private(set) var viewSize: CanvasSize = .zero
    private(set) var contentInsets: CanvasInsets = .zero

    @Published private(set) var strokeCount: Int = 0
    @Published private(set) var generation: UInt64 = 0
    @Published private(set) var canUndo = false
    @Published private(set) var canRedo = false
    @Published private(set) var zoomPercent: Int = 100

    private var didOpen = false
    private var requestRenderHandler: (() -> Void)?

    private enum InputKeys {
        static let pencilSeen = "canvas.input.pencilSeen"
        static let manualOverride = "canvas.input.manualOverride"
        static let drawWithFinger = "canvas.input.drawWithFinger"
    }

    init(
        bridge: FastForm? = nil,
        cameraStore: UserDefaults = .standard,
        target: InputTarget = .current,
        prefersPencilOnlyDrawing: Bool = InputPolicy.systemPrefersPencilOnlyDrawing()
    ) {
        let resolvedBridge: FastForm?
        if let bridge {
            resolvedBridge = bridge
        } else {
            resolvedBridge = try? FastForm()
        }
        self.bridge = resolvedBridge
        self.cameraStore = cameraStore
        self.documentRef = resolvedBridge?.documentID ?? "untitled"
        self.sceneSync = resolvedBridge.map { SceneSync(source: $0) }
        self.editing = resolvedBridge.map { DocumentEditingAdapter(bridge: $0) }
        let state = Self.loadInputState(from: cameraStore)
        self.inputPolicy = InputPolicy(
            target: target,
            state: state,
            prefersPencilOnlyDrawing: prefersPencilOnlyDrawing
        )
        self.camera = Camera()
        refreshDocumentState()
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
        camera.pan(byViewDelta: delta)
        persistCamera()
        requestRender()
    }

    func zoom(by factor: Float, anchor: Vec2) {
        camera.zoom(by: factor, around: anchor, viewSize: viewSize)
        updateZoomPercent()
        persistCamera()
        requestRender()
    }

    /// Runs Fit on demand (toolbar/menu).
    func fit() {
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
        guard let bridge else { return }
        do {
            try bridge.undo()
            documentDidMutate()
        } catch {
            print("canvas: undo failed: \(error)")
        }
    }

    func redo() {
        guard let bridge else { return }
        do {
            try bridge.redo()
            documentDidMutate()
        } catch {
            print("canvas: redo failed: \(error)")
        }
    }

    func clear() {
        guard let bridge else { return }
        do {
            try bridge.reset()
            sceneSync?.reset()
            documentRef = bridge.documentID
            didOpen = false
            camera = Camera()
            updateViewport(size: viewSize, insets: contentInsets)
            refreshDocumentState()
            requestRender()
        } catch {
            print("canvas: clear failed: \(error)")
        }
    }

    /// Applies one semantic edit through `DocumentEditingAdapter`.
    @discardableResult
    func applyEdit(_ intent: EditIntent) -> EditReceipt? {
        guard let editing else { return nil }
        do {
            let receipt = try editing.apply(intent)
            documentDidMutate()
            return receipt
        } catch {
            print("canvas: edit failed: \(error)")
            return nil
        }
    }

    func documentDidMutate() {
        refreshDocumentState()
        requestRender()
    }

    func refreshDocumentState() {
        guard let bridge else {
            strokeCount = 0
            generation = 0
            canUndo = false
            canRedo = false
            return
        }
        strokeCount = bridge.objectCount
        generation = bridge.generation
        if let history = try? bridge.history() {
            canUndo = history.canUndo
            canRedo = history.canRedo
        }
    }

    // MARK: - Input policy

    /// Stores the policy state produced by `GestureRouter` (first-Pencil
    /// latch or manual override) so it persists across launches.
    func applyInputPolicyState(_ state: InputPolicyState) {
        inputPolicy = InputPolicy(
            target: inputPolicy.target,
            state: state,
            prefersPencilOnlyDrawing: inputPolicy.prefersPencilOnlyDrawing
        )
        cameraStore.set(state.pencilSeen, forKey: InputKeys.pencilSeen)
        cameraStore.set(state.manualOverride, forKey: InputKeys.manualOverride)
        cameraStore.set(state.drawWithFinger, forKey: InputKeys.drawWithFinger)
    }

    private static func loadInputState(from defaults: UserDefaults) -> InputPolicyState {
        InputPolicyState(
            pencilSeen: defaults.bool(forKey: InputKeys.pencilSeen),
            manualOverride: defaults.bool(forKey: InputKeys.manualOverride),
            drawWithFinger: defaults.bool(forKey: InputKeys.drawWithFinger)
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

    private func requestRender() {
        requestRenderHandler?()
    }
}
