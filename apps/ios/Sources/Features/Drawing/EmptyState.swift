import Foundation

/// The onboarding hints shown at most once each (`design/48 §2.2`).
enum OnboardingHint: String, CaseIterable, Equatable, Hashable, Sendable {
    case palette
    case undo
    case insert

    var labelKey: I18nKey {
        switch self {
        case .palette: "onboarding.hint.palette"
        case .undo: "onboarding.hint.undo"
        case .insert: "onboarding.hint.insert"
        }
    }
}

/// Persistent onboarding dismissal (`UserDefaults`); dismissed hints stay
/// dismissed across relaunches and never block drawing (`design/48 §2.2`).
final class OnboardingStore {
    static let maxHints = 3
    static let defaultsKey = "canvas.onboarding.dismissed"

    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    var dismissedHints: Set<OnboardingHint> {
        let raw = defaults.stringArray(forKey: Self.defaultsKey) ?? []
        return Set(raw.compactMap(OnboardingHint.init(rawValue:)))
    }

    /// Remaining hints, capped at three (palette, undo, insert).
    var visibleHints: [OnboardingHint] {
        let dismissed = dismissedHints
        return Array(
            OnboardingHint.allCases
                .filter { !dismissed.contains($0) }
                .prefix(Self.maxHints)
        )
    }

    var isDismissed: Bool {
        visibleHints.isEmpty
    }

    func dismiss(_ hint: OnboardingHint) {
        var dismissed = dismissedHints
        dismissed.insert(hint)
        persist(dismissed)
    }

    func dismissAll() {
        persist(Set(OnboardingHint.allCases))
    }

    private func persist(_ dismissed: Set<OnboardingHint>) {
        defaults.set(
            dismissed.map(\.rawValue).sorted(),
            forKey: Self.defaultsKey
        )
    }
}

/// Empty-state descriptor presenter (`design/48 §2.2`, `§2.6`).
///
/// The empty state is not a modal: the canvas stays live and the first
/// stroke creates the first object/document. The presenter produces only
/// neutral `UiNode` descriptors: the primary Start drawing/Open board card,
/// the Recent row (at most 8 thumbnails, modified desc) and at most three
/// onboarding hints.
enum EmptyStatePresenter {
    static let maxRecent = DocumentMeta.maxRecent

    static func tipKey(for target: InputTarget) -> I18nKey {
        switch target {
        case .pad: "empty.tip.pad"
        case .simulator: "empty.tip.simulator"
        }
    }

    static func present(
        documentEmpty: Bool,
        recent: [DocumentMeta],
        hints: [OnboardingHint],
        target: InputTarget = .pad
    ) -> [UiNode] {
        guard documentEmpty else { return [] }
        var nodes: [UiNode] = [
            primaryNode(),
            recentNode(recent),
            tipNode(target),
        ]
        for hint in hints.prefix(OnboardingStore.maxHints) {
            nodes.append(onboardingNode(hint))
        }
        return nodes
    }

    private static func primaryNode() -> UiNode {
        let title = UiNode(
            id: "empty.title",
            slot: .emptyStatePrimary,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: "empty.title", valueRef: nil),
                style: StyleRef(type: .title)
            )),
            a11y: A11yNode(labelKey: "empty.title", role: .header)
        )
        let start = UiNode(
            id: "empty.start",
            slot: .emptyStatePrimary,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(
                    labelKey: "empty.start_drawing",
                    iconId: nil,
                    role: .primary
                ),
                style: StyleRef(role: .primary),
                command: .toolBrush
            )),
            a11y: A11yNode(labelKey: "empty.start_drawing", role: .button)
        )
        let open = UiNode(
            id: "empty.open",
            slot: .emptyStatePrimary,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(
                    labelKey: "empty.open_board",
                    iconId: nil,
                    role: .normal
                ),
                command: .libraryOpen
            )),
            a11y: A11yNode(labelKey: "empty.open_board", role: .button)
        )
        return UiNode(
            id: "empty.root",
            slot: .emptyStatePrimary,
            content: .stack(
                axis: .vertical,
                gap: .space3,
                children: [title, start, open]
            )
        )
    }

    private static func recentNode(_ recent: [DocumentMeta]) -> UiNode {
        let ordered = Array(DocumentMeta.sortedModifiedDesc(recent).prefix(maxRecent))
        guard !ordered.isEmpty else {
            return UiNode(
                id: "empty.recent.empty",
                slot: .emptyStateRecent,
                content: .leaf(Leaf(
                    kind: .text,
                    fields: .text(textKey: "library.empty", valueRef: nil),
                    style: StyleRef(type: .caption)
                )),
                a11y: A11yNode(
                    a11yID: A11yID("empty.recent.empty"),
                    labelKey: "library.empty",
                    role: .staticText
                )
            )
        }
        let thumbs = ordered.map { meta -> UiNode in
            UiNode(
                id: "empty.recent.\(meta.id.rawValue)",
                slot: .emptyStateRecent,
                content: .leaf(Leaf(
                    kind: .imageThumb,
                    fields: .imageThumb(
                        documentRef: meta.id.rawValue,
                        resourceRef: nil,
                        altKey: "library.thumb"
                    )
                )),
                a11y: A11yNode(labelKey: "library.thumb", role: .image)
            )
        }
        return UiNode(
            id: "empty.recent",
            slot: .emptyStateRecent,
            content: .stack(
                axis: .horizontal,
                gap: .space2,
                children: thumbs
            )
        )
    }

    private static func tipNode(_ target: InputTarget) -> UiNode {
        let key = tipKey(for: target)
        return UiNode(
            id: "empty.tip",
            slot: .emptyStateTip,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: key, valueRef: nil),
                style: StyleRef(type: .caption)
            )),
            a11y: A11yNode(
                a11yID: A11yID("empty.tip"),
                labelKey: key,
                role: .staticText
            )
        )
    }

    private static func onboardingNode(_ hint: OnboardingHint) -> UiNode {
        UiNode(
            id: "onboarding.hint.\(hint.rawValue)",
            slot: .emptyStateTip,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: hint.labelKey, valueRef: nil),
                style: StyleRef(type: .caption)
            )),
            a11y: A11yNode(
                a11yID: A11yID("onboarding.hint.\(hint.rawValue)"),
                labelKey: hint.labelKey,
                role: .staticText
            )
        )
    }
}
