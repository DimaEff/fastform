import Foundation

#if canImport(UIKit)
import UIKit
#endif

/// Neutral accumulator for `rollAngle` deltas (`design/50 §9.2`).
///
/// `UITouch.rollAngle` and `UIHoverGestureRecognizer.rollAngle` are absolute
/// angles since the Pencil became active; the seam receives deltas.
struct PencilRollTracker: Equatable, Sendable {
    private(set) var lastAngle: Double?
    /// Smallest delta treated as movement (radians).
    static let deadZone: Double = 0.0001

    /// Returns the delta from the previous angle, or `nil` for the baseline
    /// sample or sub-dead-zone noise.
    mutating func update(angle: Double) -> Double? {
        guard angle.isFinite else { return nil }
        defer { lastAngle = angle }
        guard let lastAngle else { return nil }
        let delta = angle - lastAngle
        guard abs(delta) >= Self.deadZone else { return nil }
        return delta
    }

    mutating func reset() {
        lastAngle = nil
    }
}

#if canImport(UIKit)
/// The only UIKit mapping for Pencil squeeze/double-tap/barrel-roll
/// (`design/50 §9.2`, Task 6).
///
/// `UIPencilInteraction.preferredTapAction` / `preferredSqueezeAction` are
/// mapped to neutral `PencilEvent`s and forwarded to `GestureRouter` through
/// its seam. The squeeze delegate only fires for `phase == .ended`; barrel
/// roll deltas come from `UITouch.rollAngle`/`UIHoverGestureRecognizer`.
@MainActor
final class PencilInteractionAdapter: NSObject, UIPencilInteractionDelegate {
    private weak var router: GestureRouter?
    private var interaction: UIPencilInteraction?
    private var hoverRecognizer: UIHoverGestureRecognizer?
    private var rollTracker = PencilRollTracker()

    init(router: GestureRouter) {
        self.router = router
        super.init()
    }

    /// Installs the Pencil interaction and hover recognizer on `view`.
    func attach(to view: UIView) {
        let interaction = UIPencilInteraction()
        interaction.delegate = self
        view.addInteraction(interaction)
        self.interaction = interaction

        let hover = UIHoverGestureRecognizer(target: self, action: #selector(handleHover(_:)))
        view.addGestureRecognizer(hover)
        hoverRecognizer = hover
    }

    func detach(from view: UIView) {
        if let interaction {
            view.removeInteraction(interaction)
        }
        if let hoverRecognizer {
            view.removeGestureRecognizer(hoverRecognizer)
        }
        interaction = nil
        hoverRecognizer = nil
    }

    /// Maps the SDK `UIPencilPreferredAction` raw value into the neutral DTO.
    static func preferredAction(_ sdkAction: UIPencilPreferredAction) -> PencilPreferredAction {
        PencilPreferredAction(sdkRawValue: Int(sdkAction.rawValue))
    }

    // MARK: - UIPencilInteractionDelegate

    func pencilInteraction(
        _ interaction: UIPencilInteraction,
        didReceiveTap tap: UIPencilInteraction.Tap
    ) {
        let action = Self.preferredAction(UIPencilInteraction.preferredTapAction)
        deliver(.doubleTap(action: action))
    }

    func pencilInteraction(
        _ interaction: UIPencilInteraction,
        didReceiveSqueeze squeeze: UIPencilInteraction.Squeeze
    ) {
        // Only the discrete `.ended` phase triggers a squeeze action; began/
        // changed/cancelled are ignored.
        guard squeeze.phase == .ended else { return }
        let action = Self.preferredAction(UIPencilInteraction.preferredSqueezeAction)
        deliver(.squeeze(action: action, phase: .ended))
    }

    // MARK: - Barrel roll

    /// Observes one Pencil touch's `rollAngle` and delivers a delta event.
    func handleRoll(for touch: UITouch) {
        guard touch.type == .pencil else { return }
        guard let delta = rollTracker.update(angle: Double(touch.rollAngle)) else { return }
        deliver(.barrelRoll(deltaRadians: delta))
    }

    @objc private func handleHover(_ recognizer: UIHoverGestureRecognizer) {
        guard recognizer.state == .changed else { return }
        guard let delta = rollTracker.update(angle: Double(recognizer.rollAngle)) else { return }
        deliver(.barrelRoll(deltaRadians: delta))
    }

    private func deliver(_ event: PencilEvent) {
        _ = router?.process(event)
    }
}
#else
/// Host-only stub; the UIKit adapter compiles on iOS only.
final class PencilInteractionAdapter {
    private weak var router: GestureRouter?
    init(router: GestureRouter) {
        self.router = router
    }
    func deliver(_ event: PencilEvent) {
        _ = router?.process(event)
    }
}
#endif
