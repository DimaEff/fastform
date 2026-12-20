import Foundation

/// Renderer layout input (`design/48 §3.5`).
///
/// Layout and theme are renderer inputs, never fields of `UiNode` JSON:
/// compact changes presentation (overlay/sheet), not the descriptor.
struct LayoutContext: Equatable, Sendable {
    enum SizeClass: String, Equatable, Sendable {
        case regular
        case compact
    }

    var sizeClass: SizeClass
    var width: CGFloat

    init(sizeClass: SizeClass = .regular, width: CGFloat = 1024) {
        self.sizeClass = sizeClass
        self.width = width
    }

    static let regular = LayoutContext()
    static let compact = LayoutContext(sizeClass: .compact, width: 390)
}

/// Renderer theme input (`design/48 §3.4–3.5`). Never part of `UiNode`.
struct Theme: Equatable, Sendable {
    enum ColorScheme: String, Equatable, Sendable {
        case light
        case dark
    }

    var colorScheme: ColorScheme

    init(colorScheme: ColorScheme = .light) {
        self.colorScheme = colorScheme
    }

    static let light = Theme(colorScheme: .light)
    static let dark = Theme(colorScheme: .dark)
}

/// Host accessibility settings injected into slot subtrees.
struct UiA11y: Equatable, Sendable {
    var reduceMotion: Bool
    var boldText: Bool
    var dynamicTypeScale: CGFloat
    var voiceOver: Bool

    init(
        reduceMotion: Bool = false,
        boldText: Bool = false,
        dynamicTypeScale: CGFloat = 1,
        voiceOver: Bool = false
    ) {
        self.reduceMotion = reduceMotion
        self.boldText = boldText
        self.dynamicTypeScale = dynamicTypeScale
        self.voiceOver = voiceOver
    }
}

/// Resolved focus order exposed to rendered nodes.
struct UiFocusOrder: Equatable, Sendable {
    var nodeIDs: [StableID]

    init(nodeIDs: [StableID] = []) {
        self.nodeIDs = nodeIDs
    }

    init(_ order: FocusOrder) {
        nodeIDs = order.nodeIDs
    }
}

/// Host-injected command dispatch for slot subtrees (`design/48 §3.5`).
///
/// The environment carries the closed `CommandId` vocabulary; events still
/// flow through `CommandDispatcher`, never directly into the document.
struct UiDispatch {
    var send: (CommandId) -> Void

    init(send: @escaping (CommandId) -> Void = { _ in }) {
        self.send = send
    }

    func callAsFunction(_ command: CommandId) {
        send(command)
    }

    static let noop = UiDispatch()
}

/// Optional dimension: `nil` means the element fills the slot along that axis.
struct SlotSize: Equatable, Hashable, Sendable {
    var width: CGFloat?
    var height: CGFloat?

    init(width: CGFloat? = nil, height: CGFloat? = nil) {
        self.width = width
        self.height = height
    }

    static let fill = SlotSize(width: nil, height: nil)

    static func fixed(_ width: CGFloat, _ height: CGFloat) -> SlotSize {
        SlotSize(width: width, height: height)
    }

    var aspectRatio: CGFloat? {
        guard let width, let height, height > 0 else { return nil }
        return width / height
    }
}

/// Floating tool capsule metrics (`design/48 §2.3`, `§2.8`).
struct ToolPaletteMetrics: Equatable, Sendable {
    var height: CGFloat
    var toolSize: CGFloat
    var gap: CGFloat
    var padding: CGFloat
}

/// Dynamic Type limits for host chrome (`design/48 §2.14`): chrome follows
/// Dynamic Type up to AX3 and clamps beyond it.
enum DynamicTypeLimit {
    /// AX3 body line scale relative to the default large size (40/17).
    static let ax3Scale: CGFloat = 2.35

    static func clamp(_ scale: CGFloat) -> CGFloat {
        min(max(scale, 1), ax3Scale)
    }
}

/// Resolved chrome metrics for one accessibility setup (`plan/59` Task 21,
/// `design/48 §2.8`, `§2.14`).
struct ChromeLayout: Equatable, Sendable {
    var dynamicTypeScale: CGFloat
    var minHitTarget: CGFloat
    var bodyLineHeight: CGFloat
    var captionLineHeight: CGFloat
    var titleLineHeight: CGFloat
    var paletteHeight: CGFloat
    var toolOptions: SlotSize
    var inspectorWidth: CGFloat
}

/// Host layout metrics shared by presenters and the renderer
/// (`design/48 §2.15`, `§3.8`).
///
/// The §3.8 intrinsic-size / min-hit table is a pure function so it is
/// testable on the host: no UIKit, no font metrics and no pixel goldens.
struct SlotMetrics: Equatable, Sendable {
    let minHitTarget: CGFloat
    let capsule: ToolPaletteMetrics
    let handleSize: SlotSize
    let toolOptionsPopover: SlotSize
    let toolOptionsSheet: SlotSize
    let toolOptionsAnchorGap: CGFloat
    let inspectorRegularWidth: CGFloat
    let inspectorCompactWidth: CGFloat

    init(
        minHitTarget: CGFloat = 44,
        capsule: ToolPaletteMetrics = ToolPaletteMetrics(
            height: 56,
            toolSize: 44,
            gap: 4,
            padding: 6
        ),
        handleSize: SlotSize = SlotSize(width: 44, height: 44),
        toolOptionsPopover: SlotSize = SlotSize(width: 320, height: 220),
        toolOptionsSheet: SlotSize = SlotSize(width: 320, height: 260),
        toolOptionsAnchorGap: CGFloat = 8,
        inspectorRegularWidth: CGFloat = 320,
        inspectorCompactWidth: CGFloat = 280
    ) {
        self.minHitTarget = minHitTarget
        self.capsule = capsule
        self.handleSize = handleSize
        self.toolOptionsPopover = toolOptionsPopover
        self.toolOptionsSheet = toolOptionsSheet
        self.toolOptionsAnchorGap = toolOptionsAnchorGap
        self.inspectorRegularWidth = inspectorRegularWidth
        self.inspectorCompactWidth = inspectorCompactWidth
    }

    // MARK: - Token spacing and typography

    func space(for token: SpaceToken) -> CGFloat {
        switch token {
        case .space1: 4
        case .space2: 8
        case .space3: 12
        case .space4: 16
        case .space5: 24
        case .space6: 32
        }
    }

    /// Fixed base line-height per `type.*` token (`design/48 §3.8`:
    /// deterministic strings, not font metrics).
    func lineHeight(for token: TypeToken?) -> CGFloat {
        switch token {
        case .title: 28
        case .body, .none: 20
        case .caption: 16
        }
    }

    /// Line-height scaled by Dynamic Type and clamped at AX3.
    func lineHeight(for token: TypeToken?, dynamicTypeScale: CGFloat) -> CGFloat {
        lineHeight(for: token) * DynamicTypeLimit.clamp(dynamicTypeScale)
    }

    /// Resolved chrome metrics at the clamped Dynamic Type scale.
    ///
    /// The palette grows only as much as its body line needs; controls never
    /// shrink below the 44 pt hit target and panels keep their token widths.
    func chromeLayout(
        for a11y: UiA11y = UiA11y(),
        layout: LayoutContext = .regular
    ) -> ChromeLayout {
        let scale = DynamicTypeLimit.clamp(a11y.dynamicTypeScale)
        let body = lineHeight(for: .body, dynamicTypeScale: scale)
        let caption = lineHeight(for: .caption, dynamicTypeScale: scale)
        let title = lineHeight(for: .title, dynamicTypeScale: scale)
        let paletteHeight = max(
            capsule.height,
            max(capsule.toolSize, body) + 2 * capsule.padding
        )
        let baseOptions = toolOptionsSize(for: layout)
        let panelExtra = 2 * space(for: .space2)
        let toolOptions = SlotSize(
            width: max(baseOptions.width ?? 0, max(minHitTarget, body + panelExtra)),
            height: max(baseOptions.height ?? 0, max(minHitTarget, body + panelExtra))
        )
        return ChromeLayout(
            dynamicTypeScale: scale,
            minHitTarget: minHitTarget,
            bodyLineHeight: body,
            captionLineHeight: caption,
            titleLineHeight: title,
            paletteHeight: paletteHeight,
            toolOptions: toolOptions,
            inspectorWidth: inspectorWidth(for: layout)
        )
    }

    func previewSize(for token: PreviewSizeToken) -> SlotSize {
        switch token {
        case .s: SlotSize(width: 64, height: 64)
        case .m: SlotSize(width: 96, height: 96)
        case .l: SlotSize(width: 128, height: 128)
        }
    }

    func toolOptionsSize(for layout: LayoutContext) -> SlotSize {
        layout.sizeClass == .regular ? toolOptionsPopover : toolOptionsSheet
    }

    func inspectorWidth(for layout: LayoutContext) -> CGFloat {
        layout.sizeClass == .regular ? inspectorRegularWidth : inspectorCompactWidth
    }

    // MARK: - Intrinsic sizes and min hit

    /// Intrinsic size of one leaf per the §3.8 table.
    func intrinsicSize(
        for leaf: Leaf,
        layout: LayoutContext = .regular,
        dynamicTypeScale: CGFloat = 1
    ) -> SlotSize {
        switch leaf.kind {
        case .text:
            return SlotSize(
                width: nil,
                height: lineHeight(for: leaf.style.type, dynamicTypeScale: dynamicTypeScale)
            )
        case .icon, .button, .toggle, .slider, .colorSwatch, .segmented, .menu:
            return SlotSize(width: minHitTarget, height: minHitTarget)
        case .spacer:
            if case .spacer(let token) = leaf.fields {
                let value = space(for: token)
                return SlotSize(width: value, height: value)
            }
            return SlotSize(width: nil, height: nil)
        case .divider:
            return SlotSize(width: nil, height: 1)
        case .progress:
            return SlotSize(width: nil, height: minHitTarget)
        case .canvasSurface:
            return .fill
        case .poster, .imageThumb:
            return SlotSize(width: 88, height: 66)
        case .placeholder:
            return SlotSize(width: 88, height: 66)
        case .canvasPreview:
            if case .canvasPreview(_, let token) = leaf.fields {
                return previewSize(for: token)
            }
            return previewSize(for: .s)
        }
    }

    /// Convenience overload for table-driven tests over every `LeafKind`.
    func intrinsicSize(
        for kind: LeafKind,
        fields: LeafFields? = nil,
        style: StyleRef = StyleRef(),
        layout: LayoutContext = .regular,
        dynamicTypeScale: CGFloat = 1
    ) -> SlotSize {
        let leaf = Leaf(
            kind: kind,
            fields: fields ?? Self.defaultFields(for: kind),
            style: style
        )
        return intrinsicSize(
            for: leaf,
            layout: layout,
            dynamicTypeScale: dynamicTypeScale
        )
    }

    /// Deterministic default fields used when a table row needs only a kind.
    static func defaultFields(for kind: LeafKind) -> LeafFields {
        switch kind {
        case .text:
            .text(textKey: nil, valueRef: "tool.active")
        case .icon:
            .icon(iconId: "icon.brush", labelKey: nil)
        case .button:
            .button(labelKey: "tool.brush", iconId: nil, role: nil)
        case .toggle:
            .toggle(labelKey: "tool.finger", valueRef: "tool.finger")
        case .slider:
            .slider(
                labelKey: "panel.brush.size",
                valueRef: "panel.brush.size",
                min: 1,
                max: 10,
                step: 1
            )
        case .colorSwatch:
            .colorSwatch(labelKey: "panel.brush.color", valueRef: "panel.brush.color")
        case .segmented:
            .segmented(
                options: [
                    SegmentedOption(
                        id: "opt",
                        labelKey: "tool.brush",
                        value: .string("brush")
                    ),
                ],
                valueRef: "selection.mode"
            )
        case .menu:
            .menu(
                labelKey: "edit.menu",
                items: [
                    MenuItem(id: "item", labelKey: "edit.delete", command: .editDelete),
                ]
            )
        case .spacer:
            .spacer(space: .space2)
        case .divider:
            .divider
        case .progress:
            .progress(labelKey: nil, valueRef: "document.saved")
        case .canvasSurface:
            .canvasSurface(
                documentRef: "doc",
                surfaceId: "canvas.primary",
                cameraRef: nil
            )
        case .poster:
            .poster(resourceRef: "res.1", placeholder: nil, mediaType: nil, altKey: nil)
        case .placeholder:
            .placeholder(reasonKey: "placeholder.unknown_kind", detailKey: nil, iconId: nil)
        case .imageThumb:
            .imageThumb(documentRef: "doc", resourceRef: nil, altKey: nil)
        case .canvasPreview:
            .canvasPreview(previewRef: "selection", previewSize: .s)
        }
    }
}
