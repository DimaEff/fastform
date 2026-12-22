import Combine
import Foundation

/// Appearance options persisted by Settings (`design/48 §2.14`, U7).
enum AppearanceSetting: String, CaseIterable, Equatable, Sendable {
    case system
    case light
    case dark

    var labelKey: I18nKey {
        switch self {
        case .system: "settings.appearance.system"
        case .light: "settings.appearance.light"
        case .dark: "settings.appearance.dark"
        }
    }
}

/// Owner of the user-facing Settings choices (`plan/59` Task 19, U7,
/// `design/48 §2.11`, `§2.14`).
///
/// Appearance (light/dark/system), language (en/ru) and the manual
/// draw-with-finger override persist in `UserDefaults`. The manual override
/// wins over the first-Pencil latch because Settings and the canvas share
/// the same persisted `InputPolicyState` keys; changing Settings never makes
/// the document read-only or otherwise blocks drawing.
final class SettingsPresenter: ObservableObject, InputPolicyOwning {
    static let appearanceKey = "ui.settings.appearance"
    static let languageKey = "ui.settings.language"
    /// Pencil prediction preference (default On, M5-D5(a)).
    static let predictionKey = "settings.pencil_prediction"

    /// Every catalog key rendered for Settings, asserted by en/ru parity
    /// tests (`design/48 §2.14`).
    static let localizationKeys: [I18nKey] = [
        "settings.title",
        "settings.appearance",
        "settings.appearance.system",
        "settings.appearance.light",
        "settings.appearance.dark",
        "settings.language",
        "settings.language.en",
        "settings.language.ru",
        "settings.draw_with_finger",
        "settings.pencil_prediction",
        "settings.on",
        "settings.off",
    ]

    private let defaults: UserDefaults
    private let target: InputTarget
    private let prefersPencilOnlyDrawing: Bool

    @Published private(set) var appearance: AppearanceSetting
    @Published private(set) var language: UiLocale
    @Published private(set) var inputState: InputPolicyState
    @Published private(set) var predictionEnabled: Bool

    /// Canvas/router callback; invoked only for user/tool policy changes,
    /// never while adopting a state the canvas already persisted.
    var onInputPolicyChange: ((InputPolicyState) -> Void)?

    init(
        defaults: UserDefaults = .standard,
        target: InputTarget = .current,
        prefersPencilOnlyDrawing: Bool = InputPolicy.systemPrefersPencilOnlyDrawing()
    ) {
        self.defaults = defaults
        self.target = target
        self.prefersPencilOnlyDrawing = prefersPencilOnlyDrawing
        appearance = AppearanceSetting(
            rawValue: defaults.string(forKey: Self.appearanceKey) ?? ""
        ) ?? .system
        language = UiLocale(
            rawValue: defaults.string(forKey: Self.languageKey) ?? ""
        ) ?? .en
        inputState = Self.loadInputState(from: defaults)
        predictionEnabled = Self.loadPrediction(from: defaults)
    }

    // MARK: - Derived policy

    var inputPolicy: InputPolicy {
        InputPolicy(
            target: target,
            state: inputState,
            prefersPencilOnlyDrawing: prefersPencilOnlyDrawing
        )
    }

    var effectiveDrawWithFinger: Bool {
        inputPolicy.effectiveDrawWithFinger
    }

    // MARK: - Appearance and language

    func setAppearance(_ value: AppearanceSetting) {
        appearance = value
        defaults.set(value.rawValue, forKey: Self.appearanceKey)
    }

    func setLanguage(_ value: UiLocale) {
        language = value
        defaults.set(value.rawValue, forKey: Self.languageKey)
    }

    // MARK: - Pencil prediction

    /// `settings.pencil_prediction`: On by default; Off persists across
    /// relaunches and switches drawing to the M4 delivered-only path.
    func setPredictionEnabled(_ enabled: Bool) {
        predictionEnabled = enabled
        defaults.set(enabled, forKey: Self.predictionKey)
    }

    private static func loadPrediction(from defaults: UserDefaults) -> Bool {
        defaults.object(forKey: Self.predictionKey) as? Bool ?? true
    }

    // MARK: - Draw with finger

    /// A manual user choice overrides the Pencil latch and persists
    /// (`design/48 §2.11`); drawing itself is never blocked by Settings.
    func setDrawWithFinger(_ enabled: Bool) {
        var policy = inputPolicy
        policy.setDrawWithFinger(enabled)
        apply(state: policy.state, notify: true)
    }

    /// Records the first (and subsequent) Pencil contact latch. Without a
    /// manual override this forces finger drawing off.
    func observePencilTouch() {
        var policy = inputPolicy
        policy.observePencilTouch()
        apply(state: policy.state, notify: true)
    }

    /// Adopts a state already persisted by the canvas/router (for example
    /// the first-Pencil latch from `GestureRouter`). Does not echo back to
    /// the canvas.
    func adoptInputState(_ state: InputPolicyState) {
        guard state != inputState else { return }
        inputState = state
        persistInputState()
    }

    /// Re-reads all settings from `UserDefaults` (relaunch refresh/tests).
    func reload() {
        appearance = AppearanceSetting(
            rawValue: defaults.string(forKey: Self.appearanceKey) ?? ""
        ) ?? .system
        language = UiLocale(
            rawValue: defaults.string(forKey: Self.languageKey) ?? ""
        ) ?? .en
        inputState = Self.loadInputState(from: defaults)
        predictionEnabled = Self.loadPrediction(from: defaults)
    }

    private func apply(state: InputPolicyState, notify: Bool) {
        inputState = state
        persistInputState()
        if notify {
            onInputPolicyChange?(state)
        }
    }

    private func persistInputState() {
        defaults.set(inputState.pencilSeen, forKey: InputPolicyKeys.pencilSeen)
        defaults.set(inputState.manualOverride, forKey: InputPolicyKeys.manualOverride)
        defaults.set(inputState.drawWithFinger, forKey: InputPolicyKeys.drawWithFinger)
    }

    private static func loadInputState(from defaults: UserDefaults) -> InputPolicyState {
        InputPolicyState(
            pencilSeen: defaults.bool(forKey: InputPolicyKeys.pencilSeen),
            manualOverride: defaults.bool(forKey: InputPolicyKeys.manualOverride),
            drawWithFinger: defaults.bool(forKey: InputPolicyKeys.drawWithFinger)
        )
    }
}
