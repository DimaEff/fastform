import SwiftUI

/// Hit-test policy of the presence overlay (`design/48 §5`).
///
/// The overlay is a separate visual pass and never intercepts input; remote
/// selections are drawn in the actor color and are never locally selectable.
enum PresenceOverlayPolicy {
    static let allowsHitTesting = false
    static let separatePass = true
    static let hitTestable = false

    /// The overlay never intercepts a point, over cursors or selections.
    static func hitTest(at point: Vec2, in model: PresenceOverlayModel) -> Bool {
        _ = point
        _ = model
        return allowsHitTesting
    }

    /// Remote selections are never picked into the local selection.
    static func pick(at point: Vec2, in model: PresenceOverlayModel) -> UInt64? {
        _ = point
        _ = model
        return nil
    }
}

/// Localized display labels for the presence stub (`design/48 §5`).
enum PresenceLabel {
    static func defaultKey(for actor: UInt64) -> I18nKey? {
        switch actor {
        case 1: "presence.actor.one"
        case 2: "presence.actor.two"
        default: nil
        }
    }

    static func resolvedName(for presence: Presence, locale: UiLocale) -> String {
        if let displayName = presence.displayName, !displayName.isEmpty {
            return displayName
        }
        if let key = defaultKey(for: presence.actor) {
            return Strings.text(key, locale: locale)
        }
        return "Actor \(presence.actor)"
    }

    static func initials(for label: String) -> String {
        let letters = label
            .split(whereSeparator: { $0 == " " || $0 == "-" || $0 == "_" })
            .prefix(2)
            .compactMap { $0.first }
            .map { String($0).uppercased() }
            .joined()
        return letters.isEmpty ? "?" : letters
    }
}

/// One remote cursor marker in screen space.
struct PresenceCursor: Equatable, Hashable, Sendable {
    var actor: UInt64
    var actorColor: ActorColor
    var screenPoint: Vec2
    var label: String
}

/// Pure overlay plan: separate pass, sorted by `ActorId`, with the actor
/// colors and no hit-testable items (`design/48 §5`).
struct PresenceOverlayModel: Equatable, Sendable {
    var pass: SlotId
    var cursors: [PresenceCursor]
    var selections: [RemoteSelection]

    var allowsHitTesting: Bool { PresenceOverlayPolicy.allowsHitTesting }

    static let empty = PresenceOverlayModel(
        pass: .overlayPresence,
        cursors: [],
        selections: []
    )

    static func layout(
        presences: [Presence],
        camera: Camera,
        viewSize: CanvasSize,
        locale: UiLocale = .en
    ) -> PresenceOverlayModel {
        let ordered = presences.sorted { $0.actor < $1.actor }
        var cursors: [PresenceCursor] = []
        var selections: [RemoteSelection] = []
        for presence in ordered {
            if let cursor = presence.cursor {
                let screen = camera.screenPoint(
                    forDocument: Vec2(x: cursor.x, y: cursor.y),
                    viewSize: viewSize
                )
                cursors.append(PresenceCursor(
                    actor: presence.actor,
                    actorColor: presence.actorColor,
                    screenPoint: screen,
                    label: PresenceLabel.resolvedName(for: presence, locale: locale)
                ))
            }
            if !presence.selection.isEmpty {
                selections.append(RemoteSelection(presence: presence))
            }
        }
        return PresenceOverlayModel(
            pass: .overlayPresence,
            cursors: cursors,
            selections: selections
        )
    }
}

/// Draws remote cursors and selections in their deterministic actor colors
/// in a separate, non-hit-testable pass (`design/48 §5`).
struct PresenceOverlay: View {
    static let allowsHitTesting = false
    static let pass: SlotId = .overlayPresence

    let presences: [Presence]
    let camera: Camera
    let viewSize: CanvasSize
    let locale: UiLocale
    let palette: [Color]

    init(
        presences: [Presence],
        camera: Camera,
        viewSize: CanvasSize,
        locale: UiLocale = .en,
        palette: [Color]
    ) {
        self.presences = presences
        self.camera = camera
        self.viewSize = viewSize
        self.locale = locale
        self.palette = palette
    }

    var body: some View {
        let model = PresenceOverlayModel.layout(
            presences: presences,
            camera: camera,
            viewSize: viewSize,
            locale: locale
        )
        Canvas { context, _ in
            guard viewSize.width > 0, viewSize.height > 0 else { return }
            for selection in model.selections {
                guard let bounds = selection.selection.bounds else { continue }
                let color = presenceColor(selection.actorColor, palette: palette)
                let path = Path(screenRect(bounds))
                context.fill(path, with: .color(color.opacity(0.12)))
                context.stroke(path, with: .color(color), lineWidth: 1.5)
            }
            for cursor in model.cursors {
                let color = presenceColor(cursor.actorColor, palette: palette)
                let origin = CGPoint(
                    x: CGFloat(cursor.screenPoint.x),
                    y: CGFloat(cursor.screenPoint.y)
                )
                var pointer = Path()
                pointer.move(to: origin)
                pointer.addLine(to: CGPoint(x: origin.x + 10, y: origin.y + 16))
                pointer.addLine(to: CGPoint(x: origin.x + 4, y: origin.y + 15))
                pointer.addLine(to: CGPoint(x: origin.x + 2, y: origin.y + 22))
                pointer.closeSubpath()
                context.fill(pointer, with: .color(color))
                context.stroke(pointer, with: .color(Color.primary), lineWidth: 1)
                let tag = Text(cursor.label).font(.caption)
                context.draw(
                    tag,
                    at: CGPoint(x: origin.x + 12, y: origin.y + 20),
                    anchor: .topLeading
                )
            }
        }
        .allowsHitTesting(Self.allowsHitTesting)
        .accessibilityHidden(true)
    }

    private func screenRect(_ bounds: RectRef) -> CGRect {
        let topLeft = camera.screenPoint(
            forDocument: Vec2(x: bounds.x, y: bounds.y),
            viewSize: viewSize
        )
        let bottomRight = camera.screenPoint(
            forDocument: Vec2(x: bounds.x + bounds.w, y: bounds.y + bounds.h),
            viewSize: viewSize
        )
        return CGRect(
            x: CGFloat(min(topLeft.x, bottomRight.x)),
            y: CGFloat(min(topLeft.y, bottomRight.y)),
            width: CGFloat(abs(bottomRight.x - topLeft.x)),
            height: CGFloat(abs(bottomRight.y - topLeft.y))
        )
    }
}

/// Pure avatar stack model for the toolbar trailing slot, ordered by
/// `ActorId` with deterministic actor colors (`design/48 §5`).
struct AvatarStackModel: Equatable, Sendable {
    struct Avatar: Equatable, Hashable, Sendable {
        var actor: UInt64
        var actorColor: ActorColor
        var label: String
        var initials: String
    }

    var avatars: [Avatar]

    static let empty = AvatarStackModel(avatars: [])

    static func present(
        _ presences: [Presence],
        locale: UiLocale = .en
    ) -> AvatarStackModel {
        let ordered = presences.sorted { $0.actor < $1.actor }
        return AvatarStackModel(avatars: ordered.map { presence in
            let label = PresenceLabel.resolvedName(for: presence, locale: locale)
            return Avatar(
                actor: presence.actor,
                actorColor: presence.actorColor,
                label: label,
                initials: PresenceLabel.initials(for: label)
            )
        })
    }
}

/// The toolbar trailing avatar stack (`design/48 §5`).
struct AvatarStack: View {
    let presences: [Presence]
    let locale: UiLocale
    let palette: [Color]

    init(
        presences: [Presence],
        locale: UiLocale = .en,
        palette: [Color]
    ) {
        self.presences = presences
        self.locale = locale
        self.palette = palette
    }

    var body: some View {
        let model = AvatarStackModel.present(presences, locale: locale)
        HStack(spacing: -6) {
            ForEach(model.avatars, id: \.actor) { avatar in
                Text(avatar.initials)
                    .font(.caption2.bold())
                    .foregroundStyle(.background)
                    .frame(width: 28, height: 28)
                    .background(
                        presenceColor(avatar.actorColor, palette: palette),
                        in: Circle()
                    )
                    .accessibilityLabel(avatar.label)
            }
        }
        .accessibilityElement(children: .contain)
    }
}

/// Collaborate is visible but disabled in M4: network, iCloud and CRDT are
/// out of scope (`design/48 §5`, `§3.4`). The disabled reason is rendered,
/// never hidden or fake-enabled.
enum CollaborateHook {
    static let command: CommandId = .uiCollaborate
    static let isEnabled = false
    static let isAvailable = false
    static let showsDisabledReason = true
    static let titleKey: I18nKey = "collaborate.title"
    static let reasonKey: I18nKey = "collaborate.later"

    static func node() -> UiNode {
        let button = UiNode(
            id: "toolbar.collaborate.button",
            slot: .toolbarTrailing,
            content: .leaf(Leaf(
                kind: .button,
                fields: .button(labelKey: titleKey, iconId: nil, role: .normal),
                style: StyleRef(),
                command: command,
                enabled: "collaborate.enabled"
            )),
            a11y: A11yNode(labelKey: titleKey, hintKey: reasonKey, role: .button)
        )
        let reason = UiNode(
            id: "toolbar.collaborate.reason",
            slot: .toolbarTrailing,
            content: .leaf(Leaf(
                kind: .text,
                fields: .text(textKey: reasonKey, valueRef: nil),
                style: StyleRef(type: .caption)
            ))
        )
        return UiNode(
            id: "toolbar.collaborate",
            slot: .toolbarTrailing,
            content: .stack(axis: .horizontal, gap: .space1, children: [button, reason])
        )
    }
}

/// Host chrome for the disabled Collaborate hook (`design/48 §5`).
struct CollaborateControl: View {
    let locale: UiLocale

    var body: some View {
        HStack(spacing: 4) {
            Button(Strings.text(CollaborateHook.titleKey, locale: locale)) {}
                .disabled(!CollaborateHook.isEnabled)
                .accessibilityHint(Strings.text(CollaborateHook.reasonKey, locale: locale))
            Text(Strings.text(CollaborateHook.reasonKey, locale: locale))
                .font(.caption2)
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }
}

private func presenceColor(_ actorColor: ActorColor, palette: [Color]) -> Color {
    guard !palette.isEmpty else { return Color.primary }
    return palette[actorColor.paletteIndex % palette.count]
}
