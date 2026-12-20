import SwiftUI

/// Fallback view for unknown leaf kinds and rejected panel/preview
/// placements (`design/48 §3.7`–`§3.8`).
struct PlaceholderView: View {
    let reasonKey: I18nKey
    let detailKey: I18nKey?
    let iconId: IconId?

    @Environment(\.uiLocale) private var locale

    init(reasonKey: I18nKey, detailKey: I18nKey? = nil, iconId: IconId? = nil) {
        self.reasonKey = reasonKey
        self.detailKey = detailKey
        self.iconId = iconId
    }

    var body: some View {
        VStack(spacing: 4) {
            RoundedRectangle(cornerRadius: UiTokens.Radius.s)
                .strokeBorder(UiTokens.Color.plugin, lineWidth: 1)
                .frame(width: 24, height: 24)
            Text(Strings.text(reasonKey, locale: locale))
                .font(.caption)
                .foregroundStyle(UiTokens.Color.plugin)
                .multilineTextAlignment(.center)
            if let detailKey {
                Text(Strings.text(detailKey, locale: locale))
                    .font(.caption2)
                    .foregroundStyle(UiTokens.Color.plugin)
            }
        }
        .padding(6)
        .frame(minWidth: 88, minHeight: 66)
        .background(UiTokens.Color.surface, in: RoundedRectangle(cornerRadius: UiTokens.Radius.s))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Strings.text(reasonKey, locale: locale))
    }
}

private extension ColorToken {
    var viewColor: Color {
        switch self {
        case .colorCanvas: UiTokens.Color.canvas
        case .colorSurface: UiTokens.Color.surface
        case .colorAccent: UiTokens.Color.accent
        case .colorSelection: UiTokens.Color.selection
        case .colorDanger: UiTokens.Color.danger
        case .colorPlugin: UiTokens.Color.plugin
        }
    }
}

private extension TypeToken {
    var font: Font {
        switch self {
        case .title: UiTokens.Typography.title
        case .body: UiTokens.Typography.body
        case .caption: UiTokens.Typography.caption
        }
    }
}

private func localized(_ key: I18nKey?, locale: UiLocale, fallback: String = "") -> String {
    guard let key else { return fallback }
    return Strings.text(key, locale: locale)
}

/// Maps a `LeafPrimitive` to its concrete SwiftUI primitive.
struct LeafPrimitiveView: View {
    let leaf: Leaf
    let primitive: LeafPrimitive
    let environment: SlotEnvironment

    var body: some View {
        Group {
            switch primitive {
            case .text:
                textView
            case .icon:
                iconView
            case .button:
                buttonView
            case .toggle:
                toggleView
            case .slider:
                sliderView
            case .colorSwatch:
                colorSwatchView
            case .segmented:
                segmentedView
            case .menu:
                menuView
            case .spacer:
                spacerView
            case .divider:
                Divider()
            case .progress:
                progressView
            case .canvasSurface:
                canvasSurfaceView
            case .poster:
                mediaView(altKey: posterAltKey)
            case .placeholder:
                placeholderView
            case .imageThumb:
                mediaView(altKey: thumbAltKey)
            case .canvasPreview:
                canvasPreviewView
            }
        }
        .accessibilityIdentifier(leafAccessibilityID)
    }

    private var metrics: SlotMetrics { environment.metrics }
    private var locale: UiLocale { environment.locale }
    private var textStyle: StyleRef { leaf.style }

    private var leafAccessibilityID: String {
        leaf.valueRef ?? leaf.style.type?.rawValue ?? leaf.kind.rawValue
    }

    private var textView: some View {
        let (textKey, valueRef) = textFields
        let label = localized(textKey, locale: locale, fallback: valueRef ?? "")
        return Text(label)
            .font((textStyle.type ?? .body).font)
            .frame(minHeight: metrics.lineHeight(for: textStyle.type))
    }

    private var iconView: some View {
        let label = iconFields.labelKey.map { localized($0, locale: locale) }
        return Image(systemName: "circle")
            .frame(
                minWidth: metrics.minHitTarget,
                minHeight: metrics.minHitTarget
            )
            .accessibilityLabel(label ?? iconFields.iconId)
    }

    private var buttonView: some View {
        let fields = buttonFields
        let isActive = leaf.style.color == .colorAccent
        let action = {
            if let command = leaf.command {
                environment.dispatch(command)
            }
        }
        return Button(action: action) {
            HStack(spacing: 4) {
                if let iconId = fields.iconId {
                    Image(systemName: "circle").accessibilityLabel(iconId)
                }
                Text(localized(fields.labelKey, locale: locale))
            }
            .frame(
                minWidth: metrics.minHitTarget,
                minHeight: metrics.minHitTarget
            )
            .padding(.horizontal, isActive ? 6 : 0)
            .background(
                isActive ? UiTokens.Color.accent.opacity(0.18) : Color.clear,
                in: RoundedRectangle(cornerRadius: UiTokens.Radius.s)
            )
        }
        .buttonStyle(.plain)
        .foregroundStyle(Color.primary)
        .accessibilityIdentifier(fields.labelKey)
        .disabled(leaf.command == nil)
    }

    private var toggleView: some View {
        let fields = toggleFields
        return Toggle(isOn: .constant(false)) {
            Text(localized(fields.labelKey, locale: locale))
        }
        .frame(minHeight: metrics.minHitTarget)
    }

    private var sliderView: some View {
        let fields = sliderFields
        let range = fields.min < fields.max ? fields.min...fields.max : 0...1
        let step = fields.step > 0 ? fields.step : 1
        return VStack(alignment: .leading, spacing: 0) {
            Text(localized(fields.labelKey, locale: locale))
                .font(.caption)
            Slider(value: .constant(range.lowerBound), in: range, step: step)
        }
        .frame(minHeight: metrics.minHitTarget)
    }

    private var colorSwatchView: some View {
        let (labelKey, _) = colorSwatchFields
        let fill = leaf.style.color?.viewColor ?? UiTokens.Color.plugin
        return RoundedRectangle(cornerRadius: UiTokens.Radius.s)
            .fill(fill)
            .frame(
                minWidth: metrics.minHitTarget,
                minHeight: metrics.minHitTarget
            )
            .accessibilityLabel(localized(labelKey, locale: locale, fallback: "color"))
    }

    private var segmentedView: some View {
        let fields = segmentedFields
        return HStack(spacing: 4) {
            ForEach(Array(fields.options.enumerated()), id: \.offset) { _, option in
                let command = segmentedCommand(for: option)
                Button {
                    if let command {
                        environment.dispatch(command)
                    }
                } label: {
                    Text(localized(option.labelKey, locale: locale))
                        .padding(.horizontal, 6)
                        .frame(minHeight: metrics.minHitTarget)
                }
                .buttonStyle(.plain)
                .disabled(command == nil)
                .accessibilityIdentifier(option.id)
            }
        }
        .frame(minWidth: metrics.minHitTarget)
    }

    /// A segmented option value that names a closed host command dispatches
    /// through the host sink (for example `selection.mode.*`).
    private func segmentedCommand(for option: SegmentedOption) -> CommandId? {
        guard case .string(let value) = option.value,
              let command = CommandId(rawValue: value),
              command.isBuiltIn
        else {
            return nil
        }
        return command
    }

    private var menuView: some View {
        let fields = menuFields
        return Menu {
            ForEach(Array(fields.items.enumerated()), id: \.offset) { _, item in
                Button(localized(item.labelKey, locale: locale)) {
                    environment.dispatch(item.command)
                }
            }
        } label: {
            Text(localized(fields.labelKey, locale: locale))
                .frame(minHeight: metrics.minHitTarget)
        }
    }

    private var spacerView: some View {
        let value: CGFloat
        if case .spacer(let token) = leaf.fields {
            value = metrics.space(for: token)
        } else {
            value = 0
        }
        return Color.clear.frame(width: value, height: value)
    }

    private var progressView: some View {
        let (labelKey, _) = progressFields
        return VStack(alignment: .leading, spacing: 0) {
            if let labelKey {
                Text(localized(labelKey, locale: locale)).font(.caption)
            }
            ProgressView().frame(minHeight: metrics.minHitTarget)
        }
    }

    private var canvasSurfaceView: some View {
        let surfaceId: String
        if case .canvasSurface(_, let id, _) = leaf.fields {
            surfaceId = id
        } else {
            surfaceId = "canvas.primary"
        }
        return Group {
            if let builder = environment.canvasSurfaceBuilder {
                builder()
                    .id(surfaceId)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Rectangle()
                    .fill(UiTokens.Color.canvas)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func mediaView(altKey: I18nKey?) -> some View {
        RoundedRectangle(cornerRadius: UiTokens.Radius.m)
            .fill(UiTokens.Color.surface)
            .overlay {
                Text(localized(altKey, locale: locale, fallback: "media"))
                    .font(.caption)
                    .foregroundStyle(UiTokens.Color.plugin)
            }
            .aspectRatio(4.0 / 3.0, contentMode: .fit)
            .frame(minWidth: 88, minHeight: 66)
    }

    private var canvasPreviewView: some View {
        let size: SlotSize
        if case .canvasPreview(_, let token) = leaf.fields {
            size = metrics.previewSize(for: token)
        } else {
            size = metrics.previewSize(for: .s)
        }
        return RoundedRectangle(cornerRadius: UiTokens.Radius.s)
            .fill(UiTokens.Color.surface)
            .frame(width: size.width, height: size.height)
            .overlay {
                RoundedRectangle(cornerRadius: UiTokens.Radius.s)
                    .strokeBorder(UiTokens.Color.plugin, lineWidth: 1)
            }
    }

    private var placeholderView: some View {
        if case .placeholder(let reasonKey, let detailKey, let iconId) = leaf.fields {
            return PlaceholderView(
                reasonKey: reasonKey,
                detailKey: detailKey,
                iconId: iconId
            )
        }
        return PlaceholderView(reasonKey: RenderPlaceholderReason.unknownKind)
    }

    // MARK: - Closed field accessors

    private var textFields: (I18nKey?, ValueRef?) {
        if case .text(let key, let ref) = leaf.fields { return (key, ref) }
        return (nil, nil)
    }

    private var iconFields: (iconId: IconId, labelKey: I18nKey?) {
        if case .icon(let iconId, let labelKey) = leaf.fields { return (iconId, labelKey) }
        return ("icon.placeholder", nil)
    }

    private var buttonFields: (labelKey: I18nKey, iconId: IconId?, role: ButtonRole?) {
        if case .button(let labelKey, let iconId, let role) = leaf.fields {
            return (labelKey, iconId, role)
        }
        return ("tool.brush", nil, nil)
    }

    private var toggleFields: (labelKey: I18nKey, valueRef: ValueRef) {
        if case .toggle(let labelKey, let valueRef) = leaf.fields {
            return (labelKey, valueRef)
        }
        return ("tool.finger", "tool.finger")
    }

    private var sliderFields: (labelKey: I18nKey, valueRef: ValueRef, min: Double, max: Double, step: Double) {
        if case .slider(let labelKey, let valueRef, let minValue, let maxValue, let step) = leaf.fields {
            return (labelKey, valueRef, minValue, maxValue, step)
        }
        return ("panel.brush.size", "panel.brush.size", 0, 1, 1)
    }

    private var colorSwatchFields: (labelKey: I18nKey?, valueRef: ValueRef) {
        if case .colorSwatch(let labelKey, let valueRef) = leaf.fields {
            return (labelKey, valueRef)
        }
        return (nil, "panel.brush.color")
    }

    private var segmentedFields: (options: [SegmentedOption], valueRef: ValueRef) {
        if case .segmented(let options, let valueRef) = leaf.fields {
            return (options, valueRef)
        }
        return ([], "selection.mode")
    }

    private var menuFields: (labelKey: I18nKey, items: [MenuItem]) {
        if case .menu(let labelKey, let items) = leaf.fields {
            return (labelKey, items)
        }
        return ("edit.menu", [])
    }

    private var progressFields: (labelKey: I18nKey?, valueRef: ValueRef) {
        if case .progress(let labelKey, let valueRef) = leaf.fields {
            return (labelKey, valueRef)
        }
        return (nil, "document.saved")
    }

    private var posterAltKey: I18nKey? {
        if case .poster(_, _, _, let altKey) = leaf.fields { return altKey }
        return nil
    }

    private var thumbAltKey: I18nKey? {
        if case .imageThumb(_, _, let altKey) = leaf.fields { return altKey }
        return nil
    }
}

/// Host renderer for a validated `plugin-panel.*` mount (`design/48 §3.7`,
/// `§3.9`, `§4.2`).
///
/// The renderer only reaches this view after `DescriptorRenderer` verified
/// the matching slot/zone and no forbidden ancestor. Task 17 consumes the
/// full `PanelNode` subset: every control kind renders natively from data,
/// `canvas-preview` uses its `preview.size` token (never a pixel `height`),
/// and unknown/ambiguous nodes render `PlaceholderView`.
struct PluginPanelLeafView: View {
    let zone: PanelZone
    let pluginInstance: PluginInstanceId
    let panel: PanelNode
    let environment: SlotEnvironment

    var body: some View {
        VStack(alignment: .leading, spacing: environment.metrics.space(for: .space2)) {
            if let titleKey = panel.titleKey {
                Text(Strings.text(titleKey, locale: environment.locale))
                    .font(UiTokens.Typography.title)
            } else if let titleText = panel.titleText {
                Text(titleText)
                    .font(UiTokens.Typography.title)
            }
            PanelElementView(element: panel.root, environment: environment)
        }
        .padding(environment.metrics.space(for: .space2))
        .frame(
            width: zone == .toolOptions ? 320 : nil,
            alignment: .leading
        )
        .background(
            UiTokens.Color.surface,
            in: RoundedRectangle(cornerRadius: UiTokens.Radius.m)
        )
        .accessibilityIdentifier("plugin.\(pluginInstance).\(zone.rawValue)")
    }
}

/// Recursive renderer for the normalized `PanelNode` subset.
///
/// Controls are data: no field names are hardcoded and the tree carries no
/// pixel heights. Host-owned chrome (the More button and its 320×480 sheet)
/// lives outside this view.
struct PanelElementView: View {
    let element: PanelElement
    let environment: SlotEnvironment

    private var isContainer: Bool {
        element.kind == .column || element.kind == .row
    }

    var body: some View {
        Group {
            switch element.kind {
            case .column:
                VStack(
                    alignment: .leading,
                    spacing: environment.metrics.space(for: element.gap ?? .space2)
                ) {
                    ForEach(Array((element.children ?? []).enumerated()), id: \.offset) { _, child in
                        PanelElementView(element: child, environment: environment)
                    }
                }
            case .row:
                HStack(
                    alignment: .center,
                    spacing: environment.metrics.space(for: element.gap ?? .space1)
                ) {
                    ForEach(Array((element.children ?? []).enumerated()), id: \.offset) { _, child in
                        PanelElementView(element: child, environment: environment)
                    }
                }
            case .slider:
                sliderView
            case .colorSwatch, .colorPicker:
                colorSwatchView
            case .button:
                Button(Strings.text(element.labelKey ?? "panel.brush.reset", locale: environment.locale)) {}
                    .buttonStyle(.bordered)
                    .disabled(element.id == nil)
            case .text:
                TextView(element: element, environment: environment)
            case .toggle:
                Toggle(
                    Strings.text(element.labelKey ?? "panel.brush.title", locale: environment.locale),
                    isOn: .constant(false)
                )
            case .segmented:
                segmentedView
            case .menu:
                menuView
            case .canvasPreview:
                canvasPreviewView
            case .placeholder:
                PlaceholderView(
                    reasonKey: element.reasonKey ?? RenderPlaceholderReason.unknownKind,
                    detailKey: element.detailKey,
                    iconId: element.iconId
                )
            }
        }
        .frame(minHeight: isContainer ? 0 : environment.metrics.minHitTarget, alignment: .leading)
        .accessibilityIdentifier(element.id ?? "panel.element")
    }

    private var labelText: String? {
        if let labelKey = element.labelKey {
            return Strings.text(labelKey, locale: environment.locale)
        }
        return element.labelText
    }

    private var sliderView: some View {
        let lower = element.min ?? 0
        let upper = max(element.max ?? max(lower + 0.01, 1), lower + 0.0001)
        let step = element.step ?? 0.01
        return HStack(spacing: environment.metrics.space(for: .space2)) {
            if let labelText {
                Text(labelText)
                    .font(UiTokens.Typography.body)
            }
            Slider(
                value: .constant(lower),
                in: lower...upper,
                step: step > 0 ? step : 0.01
            )
            Text(String(lower))
                .font(UiTokens.Typography.caption)
                .monospacedDigit()
        }
    }

    private var colorSwatchView: some View {
        HStack(spacing: environment.metrics.space(for: .space2)) {
            if let labelText {
                Text(labelText)
                    .font(UiTokens.Typography.body)
            }
            RoundedRectangle(cornerRadius: UiTokens.Radius.s)
                .fill(UiTokens.Color.accent)
                .frame(width: 24, height: 24)
                .overlay(
                    RoundedRectangle(cornerRadius: UiTokens.Radius.s)
                        .strokeBorder(UiTokens.Color.plugin, lineWidth: 1)
                )
        }
    }

    private var segmentedView: some View {
        let options = element.options ?? []
        return HStack(spacing: environment.metrics.space(for: .space2)) {
            if let labelText {
                Text(labelText)
                    .font(UiTokens.Typography.body)
            }
            Picker(
                labelText ?? "",
                selection: .constant(0)
            ) {
                ForEach(Array(options.enumerated()), id: \.element.id) { index, option in
                    Text(Strings.text(option.labelKey, locale: environment.locale))
                        .tag(index)
                }
            }
            .pickerStyle(.segmented)
        }
    }

    private var menuView: some View {
        let items = element.items ?? []
        return HStack(spacing: environment.metrics.space(for: .space2)) {
            if let labelText {
                Text(labelText)
                    .font(UiTokens.Typography.body)
            }
            Menu(labelText ?? "") {
                ForEach(items, id: \.id) { item in
                    Button(Strings.text(item.labelKey, locale: environment.locale)) {}
                }
            }
        }
    }

    private var canvasPreviewView: some View {
        let previewSize = environment.metrics.previewSize(for: element.previewSize ?? .s)
        return RoundedRectangle(cornerRadius: UiTokens.Radius.s)
            .strokeBorder(UiTokens.Color.plugin, lineWidth: 1)
            .frame(
                width: previewSize.width ?? 64,
                height: previewSize.height ?? 64
            )
            .overlay(
                Text(element.previewRef ?? "selection")
                    .font(UiTokens.Typography.caption)
                    .foregroundStyle(UiTokens.Color.plugin)
            )
            .accessibilityLabel(element.previewRef ?? "selection")
    }
}

/// Localized text leaf for panel nodes; bundled T0 carries `text_key`, the
/// M6 fallback carries already-sanitized `label_text`.
private struct TextView: View {
    let element: PanelElement
    let environment: SlotEnvironment

    var body: some View {
        let value: String
        if let textKey = element.textKey {
            value = Strings.text(textKey, locale: environment.locale)
        } else if let labelKey = element.labelKey {
            value = Strings.text(labelKey, locale: environment.locale)
        } else {
            value = element.labelText ?? ""
        }
        return Text(value).font(UiTokens.Typography.body)
    }
}
