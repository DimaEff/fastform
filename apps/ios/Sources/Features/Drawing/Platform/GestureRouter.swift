import Foundation

#if canImport(UIKit)
import UIKit
#endif

/// Where the app runs, used only for the `Draw with finger` default
/// (`design/48 §2.11`). No public API detects a paired Pencil.
enum InputTarget: Equatable, Sendable {
    case pad
    case simulator

    static var current: InputTarget {
        #if targetEnvironment(simulator)
        return .simulator
        #else
        return .pad
        #endif
    }
}

/// The persisted user choices for draw-with-finger (`design/48 §2.11`).
struct InputPolicyState: Equatable, Sendable {
    /// True after the first Pencil contact has ever been observed.
    var pencilSeen: Bool
    /// True once the user chose `Draw with finger` manually.
    var manualOverride: Bool
    /// The manual or latched draw-with-finger value.
    var drawWithFinger: Bool

    init(
        pencilSeen: Bool = false,
        manualOverride: Bool = false,
        drawWithFinger: Bool = false
    ) {
        self.pencilSeen = pencilSeen
        self.manualOverride = manualOverride
        self.drawWithFinger = drawWithFinger
    }
}

/// Pencil-vs-finger input policy (`design/48 §2.11`).
///
/// Defaults: iPad off, simulator on. The first Pencil contact latches
/// `pencilSeen` and forces finger drawing off unless the user has manually
/// overridden it; the manual choice always wins over the latch.
/// `prefersPencilOnlyDrawing` forces finger drawing off unconditionally.
struct InputPolicy: Equatable, Sendable {
    /// Direct touches within this window after a Pencil contact are palm and
    /// never draw.
    static let palmRejectionWindow: TimeInterval = 0.150

    var target: InputTarget
    var state: InputPolicyState
    var prefersPencilOnlyDrawing: Bool

    init(
        target: InputTarget = .current,
        state: InputPolicyState = InputPolicyState(),
        prefersPencilOnlyDrawing: Bool = false
    ) {
        self.target = target
        self.state = state
        self.prefersPencilOnlyDrawing = prefersPencilOnlyDrawing
    }

    static func defaultDrawWithFinger(for target: InputTarget) -> Bool {
        target == .simulator
    }

    static func systemPrefersPencilOnlyDrawing() -> Bool {
        #if canImport(UIKit)
        return UIPencilInteraction.prefersPencilOnlyDrawing
        #else
        return false
        #endif
    }

    /// The effective decision after defaults, latch, manual override and the
    /// system `prefersPencilOnlyDrawing` setting.
    var effectiveDrawWithFinger: Bool {
        if prefersPencilOnlyDrawing {
            return false
        }
        if state.manualOverride {
            return state.drawWithFinger
        }
        if state.pencilSeen {
            return false
        }
        return Self.defaultDrawWithFinger(for: target)
    }

    /// The first (and subsequent) Pencil contact latches `pencilSeen` and
    /// disables finger drawing unless manually overridden.
    mutating func observePencilTouch() {
        state.pencilSeen = true
        if !state.manualOverride {
            state.drawWithFinger = false
        }
    }

    /// A manual user choice overrides the latch and persists.
    mutating func setDrawWithFinger(_ enabled: Bool) {
        state.manualOverride = true
        state.drawWithFinger = enabled
    }
}

/// The neutral touch vocabulary consumed by `GestureRouter`.
enum TouchKind: Equatable, Sendable {
    case pencil
    case direct
}

enum TouchPhase: Equatable, Sendable {
    case began
    case moved
    case ended
    case cancelled
}

struct GestureTouch: Equatable, Sendable {
    var id: Int
    var kind: TouchKind
    var phase: TouchPhase
    var location: Vec2
    var timestamp: TimeInterval
}

/// Events emitted by the single gesture router.
enum GestureEvent: Equatable, Sendable {
    case strokeBegan(touchID: Int, kind: TouchKind, location: Vec2)
    case strokeMoved(touchID: Int, kind: TouchKind, location: Vec2)
    case strokeEnded(touchID: Int, kind: TouchKind)
    case strokeCancelled(touchID: Int, kind: TouchKind)
    case pan(dx: Float, dy: Float)
    case zoom(factor: Float, anchor: Vec2)
    case palmRejected(touchID: Int)
    /// Finger long press (screen point): opens a context menu, never a
    /// hidden mutation (`design/48 §2.10`).
    case contextMenu(at: Vec2)
}

/// Recognizers owned by a router (`design/48 §3.5`).
enum GestureRecognizerKind: String, CaseIterable, Sendable {
    case pan
    case pinch
    case tap
    case longPress
}

/// One slot region for `allowsHitTesting` decisions (`design/48 §3.5`).
struct SlotHitRegion: Equatable, Sendable {
    var slot: SlotId
    var rect: RectRef
    var allowsHitTesting: Bool
}

/// The single gesture owner for one canvas surface (`design/48 §2.10–2.11`,
/// `§3.5`).
///
/// One router owns every recognizer and drives Pencil-vs-direct routing:
/// Pencil draws, direct touches navigate unless `Draw with finger` is
/// effective, palm touches never draw, two-finger pan still works while a
/// Pencil stroke is active, and a Pencil contact never starts a direct
/// stroke. There are no global recognizers.
final class GestureRouter: NSObject {
    let ownerID = UUID().uuidString
    let recognizerKinds: [GestureRecognizerKind] = GestureRecognizerKind.allCases

    /// True because this router instance owns its recognizers.
    var ownsRecognizers: Bool { true }

    /// The slot hit-test regions; `allowsHitTesting` is decided per slot.
    var slotHitRegions: [SlotHitRegion] = []

    var policy: InputPolicy
    /// The active tool; the selection tool routes single-finger touches to
    /// the selection session instead of navigation/drawing (`design/48 §2.10`).
    var activeTool: ToolId = .brush
    var onPolicyChange: ((InputPolicyState) -> Void)?

    /// Events delivered asynchronously from UIKit recognizers.
    var onAsyncEvent: ((GestureEvent) -> Void)?

    private var activePencilTouchID: Int?
    private var pencilIsDown = false
    private var lastPencilTimestamp: TimeInterval?
    private var activeDirectStrokeID: Int?
    private var directTouches: [Int: Vec2] = [:]
    private var lastPanCentroid: Vec2?
    private var singlePanTouchID: Int?
    private var lastSinglePanLocation: Vec2?

    /// Pure-process navigation events are emitted unless UIKit recognizers
    /// take over navigation on device.
    private var emitsNavigationInProcess = true

    init(policy: InputPolicy) {
        self.policy = policy
        super.init()
    }

    // MARK: - Pure routing

    /// Feeds one touch through the router and returns the resulting events.
    func process(_ touch: GestureTouch) -> [GestureEvent] {
        switch touch.kind {
        case .pencil:
            return processPencil(touch)
        case .direct:
            return processDirect(touch)
        }
    }

    /// Slot-based hit testing: the topmost region containing `point` decides;
    /// points outside every region are not hit-testable.
    func allowsHitTesting(at point: Vec2) -> Bool {
        for region in slotHitRegions.reversed()
        where contains(region.rect, point: point) {
            return region.allowsHitTesting
        }
        return false
    }

    private func processPencil(_ touch: GestureTouch) -> [GestureEvent] {
        let previousState = policy.state
        policy.observePencilTouch()
        if policy.state != previousState {
            onPolicyChange?(policy.state)
        }
        lastPencilTimestamp = touch.timestamp

        var events: [GestureEvent] = []
        switch touch.phase {
        case .began:
            if let direct = activeDirectStrokeID {
                activeDirectStrokeID = nil
                singlePanTouchID = nil
                events.append(.strokeCancelled(touchID: direct, kind: .direct))
            }
            if let previous = activePencilTouchID, previous != touch.id {
                events.append(.strokeCancelled(touchID: previous, kind: .pencil))
            }
            activePencilTouchID = touch.id
            pencilIsDown = true
            events.append(.strokeBegan(touchID: touch.id, kind: .pencil, location: touch.location))
        case .moved:
            if activePencilTouchID == touch.id {
                events.append(.strokeMoved(touchID: touch.id, kind: .pencil, location: touch.location))
            }
        case .ended:
            if activePencilTouchID == touch.id {
                events.append(.strokeEnded(touchID: touch.id, kind: .pencil))
                activePencilTouchID = nil
                pencilIsDown = false
            }
        case .cancelled:
            if activePencilTouchID == touch.id {
                events.append(.strokeCancelled(touchID: touch.id, kind: .pencil))
                activePencilTouchID = nil
                pencilIsDown = false
            }
        }
        return events
    }

    private func processDirect(_ touch: GestureTouch) -> [GestureEvent] {
        var events: [GestureEvent] = []
        let palm = isPalmRejected(touch)

        switch touch.phase {
        case .began:
            directTouches[touch.id] = touch.location
            if directTouches.count >= 2 {
                if let strokeID = activeDirectStrokeID {
                    activeDirectStrokeID = nil
                    events.append(.strokeCancelled(touchID: strokeID, kind: .direct))
                }
                singlePanTouchID = nil
                lastSinglePanLocation = nil
                if palm {
                    events.append(.palmRejected(touchID: touch.id))
                }
                lastPanCentroid = centroid(of: directTouches)
            } else {
                lastPanCentroid = nil
                if palm {
                    events.append(.palmRejected(touchID: touch.id))
                } else if activeTool == .select
                    || (activeTool == .brush && policy.effectiveDrawWithFinger) {
                    activeDirectStrokeID = touch.id
                    events.append(.strokeBegan(touchID: touch.id, kind: .direct, location: touch.location))
                } else {
                    // In the eraser (and other non-drawing tools) a finger
                    // never erases; it pans or opens the context menu.
                    singlePanTouchID = touch.id
                    lastSinglePanLocation = touch.location
                }
            }

        case .moved:
            directTouches[touch.id] = touch.location
            if directTouches.count >= 2 {
                let current = centroid(of: directTouches)
                if emitsNavigationInProcess, let previous = lastPanCentroid {
                    let dx = current.x - previous.x
                    let dy = current.y - previous.y
                    if dx != 0 || dy != 0 {
                        events.append(.pan(dx: dx, dy: dy))
                    }
                }
                lastPanCentroid = current
            } else if activeDirectStrokeID == touch.id {
                events.append(.strokeMoved(touchID: touch.id, kind: .direct, location: touch.location))
            } else if singlePanTouchID == touch.id, let previous = lastSinglePanLocation {
                if emitsNavigationInProcess {
                    let dx = touch.location.x - previous.x
                    let dy = touch.location.y - previous.y
                    if dx != 0 || dy != 0 {
                        events.append(.pan(dx: dx, dy: dy))
                    }
                }
                lastSinglePanLocation = touch.location
            }

        case .ended, .cancelled:
            if activeDirectStrokeID == touch.id {
                activeDirectStrokeID = nil
                if touch.phase == .ended {
                    events.append(.strokeEnded(touchID: touch.id, kind: .direct))
                } else {
                    events.append(.strokeCancelled(touchID: touch.id, kind: .direct))
                }
            }
            if singlePanTouchID == touch.id {
                singlePanTouchID = nil
                lastSinglePanLocation = nil
            }
            directTouches.removeValue(forKey: touch.id)
            if directTouches.count >= 2 {
                lastPanCentroid = centroid(of: directTouches)
            } else {
                lastPanCentroid = nil
            }
        }

        return events
    }

    private func isPalmRejected(_ touch: GestureTouch) -> Bool {
        if pencilIsDown {
            return true
        }
        guard let last = lastPencilTimestamp else { return false }
        let delta = touch.timestamp - last
        return delta >= 0 && delta < InputPolicy.palmRejectionWindow
    }

    private func centroid(of touches: [Int: Vec2]) -> Vec2 {
        guard !touches.isEmpty else { return .zero }
        var sumX: Float = 0
        var sumY: Float = 0
        for point in touches.values {
            sumX += point.x
            sumY += point.y
        }
        let count = Float(touches.count)
        return Vec2(x: sumX / count, y: sumY / count)
    }

    private func contains(_ rect: RectRef, point: Vec2) -> Bool {
        point.x >= rect.x && point.x <= rect.x + rect.w
            && point.y >= rect.y && point.y <= rect.y + rect.h
    }

    // MARK: - UIKit recognizers

    #if canImport(UIKit)
    private var installedRecognizers: [UIGestureRecognizer] = []
    private weak var attachedView: UIView?

    /// Installs and owns the recognizers on `view`. Calling again detaches the
    /// previous set, so a router never leaves recognizers behind.
    func attachRecognizers(to view: UIView) {
        detachRecognizers()
        emitsNavigationInProcess = false

        let pan = UIPanGestureRecognizer(target: self, action: #selector(handlePan(_:)))
        pan.minimumNumberOfTouches = 2
        pan.maximumNumberOfTouches = 2
        pan.cancelsTouchesInView = false
        pan.delegate = self

        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(handlePinch(_:)))
        pinch.cancelsTouchesInView = false
        pinch.delegate = self

        let tap = UITapGestureRecognizer(target: self, action: #selector(handleTap(_:)))
        tap.cancelsTouchesInView = false
        tap.delegate = self

        let longPress = UILongPressGestureRecognizer(
            target: self,
            action: #selector(handleLongPress(_:))
        )
        longPress.cancelsTouchesInView = false
        longPress.delegate = self

        let recognizers: [UIGestureRecognizer] = [pan, pinch, tap, longPress]
        for recognizer in recognizers {
            view.addGestureRecognizer(recognizer)
        }
        installedRecognizers = recognizers
        attachedView = view
    }

    /// Detaches and releases every recognizer owned by this router.
    func detachRecognizers() {
        if let view = attachedView {
            for recognizer in installedRecognizers {
                view.removeGestureRecognizer(recognizer)
            }
        }
        installedRecognizers = []
        attachedView = nil
        emitsNavigationInProcess = true
    }

    @objc private func handlePan(_ recognizer: UIPanGestureRecognizer) {
        guard recognizer.state == .changed, let view = recognizer.view else { return }
        let translation = recognizer.translation(in: view)
        recognizer.setTranslation(.zero, in: view)
        onAsyncEvent?(
            .pan(dx: Float(translation.x), dy: Float(translation.y))
        )
    }

    @objc private func handlePinch(_ recognizer: UIPinchGestureRecognizer) {
        guard recognizer.state == .changed, let view = recognizer.view else { return }
        let location = recognizer.location(in: view)
        onAsyncEvent?(
            .zoom(
                factor: Float(recognizer.scale),
                anchor: Vec2(x: Float(location.x), y: Float(location.y))
            )
        )
        recognizer.scale = 1
    }

    @objc private func handleTap(_ recognizer: UITapGestureRecognizer) {
        // Selection taps are routed by Task 15; the recognizer stays owned
        // here so no global recognizer is needed.
    }

    @objc private func handleLongPress(_ recognizer: UILongPressGestureRecognizer) {
        guard recognizer.state == .began, let view = recognizer.view else { return }
        let location = recognizer.location(in: view)
        onAsyncEvent?(.contextMenu(at: Vec2(x: Float(location.x), y: Float(location.y))))
    }
    #endif
}

#if canImport(UIKit)
extension GestureRouter: UIGestureRecognizerDelegate {
    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer,
        shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
    ) -> Bool {
        true
    }
}
#endif
