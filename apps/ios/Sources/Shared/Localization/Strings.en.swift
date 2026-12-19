/// The UI language supported from the first screen (`design/43 P6`,
/// `design/48 §2.14`).
enum UiLocale: String, CaseIterable, Sendable {
    case en
    case ru
}

/// Host-owned UI strings keyed by the closed `I18nKey` vocabulary.
///
/// `Strings.en` and `Strings.ru` are the two catalogs; every key must exist in
/// both so switching the locale never leaves a hole in the system chrome.
enum Strings {
    /// Returns the full catalog for `locale`.
    static func catalog(_ locale: UiLocale) -> [I18nKey: String] {
        switch locale {
        case .en:
            en
        case .ru:
            ru
        }
    }

    /// Resolves `key` in `locale`, falling back to the key itself so chrome
    /// never renders an empty label.
    static func text(_ key: I18nKey, locale: UiLocale) -> String {
        catalog(locale)[key] ?? key
    }
}

extension Strings {
    /// English catalog (`design/43 P6`: English is the primary language).
    static let en: [I18nKey: String] = [
        "canvas.title": "Canvas",
        "collaborate.title": "Collaborate",
        "collaborate.later": "Available in a later update",
        "confirm.accept": "Accept",
        "confirm.cancel": "Cancel",
        "confirm.discard.title": "Discard changes?",
        "dialog.save_error.retry": "Retry",
        "dialog.save_error.title": "Couldn't save",
        "edit.delete": "Delete",
        "empty.start_drawing": "Start drawing",
        "empty.title": "Nothing here yet",
        "export.confirm": "Export",
        "export.format.pdf": "PDF",
        "export.format.png": "PNG",
        "export.title": "Export",
        "library.empty": "No documents",
        "library.moodboard": "Moodboard",
        "library.sketch": "Sketch",
        "object.provider_missing": "Provider missing",
        "object.provider_missing_detail":
            "This object needs a provider that isn't installed.",
        "object.unavailable": "Unavailable",
        "object.unavailable_detail": "This object cannot be shown right now.",
        "panel.brush.cap_segments": "Cap segments",
        "panel.brush.color": "Color",
        "panel.brush.max_width": "Max width",
        "panel.brush.min_spacing": "Min spacing",
        "panel.brush.more": "More",
        "panel.brush.not_found": "Brush unavailable",
        "panel.brush.opacity": "Opacity",
        "panel.brush.reset": "Reset",
        "panel.brush.size": "Size",
        "panel.brush.smooth_max": "Smooth max",
        "panel.brush.smooth_min": "Smooth min",
        "panel.brush.smooth_speed": "Smooth speed",
        "panel.brush.spacing_ratio": "Spacing ratio",
        "panel.brush.taper_in": "Taper in",
        "panel.brush.taper_out": "Taper out",
        "panel.brush.tilt_gain": "Tilt gain",
        "panel.brush.title": "Brush",
        "panel.brush.toggle_a": "Option A",
        "panel.brush.toggle_b": "Option B",
        "panel.brush.undo": "Undo",
        "panel.brush.w_min_ratio": "Min width ratio",
        "panel.error": "Panel error",
        "panel.missing_brush": "Brush unavailable",
        "panel.plugin.error": "Plugin error",
        "panel.plugin.error_detail": "The plugin panel could not be displayed.",
        "panel.revoked": "Panel unavailable",
        "panel.unknown_kind": "Unknown panel element",
        "presence.actor.one": "Alex",
        "presence.actor.two": "Sam",
        "recovery.message": "The last session ended unexpectedly.",
        "recovery.title": "Recovery",
        "selection.color": "Selection color",
        "selection.embedded.alt": "Embedded object",
        "selection.mode": "Selection mode",
        "selection.mode.tap": "Tap",
        "selection.mode.marquee": "Marquee",
        "selection.mode.lasso": "Lasso",
        "status.saving": "Saving...",
        "tool.brush": "Brush",
        "tool.eraser": "Eraser",
        "tool.select": "Select",
        "tool.insert": "Insert",
        "tool.insert.note": "Sticky note",
        "tool.insert.text": "Text",
        "tool.insert.shape": "Shape",
        "tool.insert.image": "Image",
        "tool.insert.file": "PDF/File",
        "tool.insert.drawing": "Drawing",
        "insert.disabled.later": "Available in a later update",
        "edit.group": "Group",
        "edit.ungroup": "Ungroup",
        "edit.arrange.forward": "Bring forward",
        "edit.arrange.backward": "Send backward",
        "edit.arrange.front": "Bring to front",
        "edit.arrange.back": "Send to back",
        "edit.delete.confirm": "Delete the selected objects?",
        "edit.duplicate": "Duplicate",
        "edit.menu": "Edit",
        "inspector.empty": "Nothing selected",
        "inspector.selection.count": "Selection",
        "inspector.stroke.title": "Stroke",
        "inspector.stroke.brush": "Brush",
        "inspector.stroke.size": "Size",
        "inspector.stroke.color": "Color",
        "inspector.stroke.samples": "Samples",
        "placeholder.unknown_kind": "Unknown element",
        "placeholder.plugin_panel_outside_slot": "Panel unavailable here",
        "placeholder.plugin_panel_zone_mismatch": "Panel zone mismatch",
        "placeholder.canvas_preview_out_of_scope": "Preview unavailable",
        "error.denied": "Permission denied",
        "error.invalid_argument": "Invalid argument",
        "error.unsupported": "Unsupported operation",
        "error.limit": "Limit exceeded",
        "error.internal": "Internal error",
        "error.cancelled": "Cancelled",
        "error.poisoned": "Internal state unavailable",
        "error.not_found": "Not found",
        "error.conflict": "Conflict",
        "error.malformed": "Malformed data",
        "error.buffer_full": "Buffer too small",
        "error.format_too_new": "File was created by a newer version",
        "error.protocol": "Protocol error",
        "error.already_applied": "Already applied",
        "library.title": "Boards",
        "library.done": "Done",
        "library.new": "New",
        "library.open": "Open",
        "library.search": "Search",
        "library.recent": "Recent",
        "library.rename": "Rename",
        "library.duplicate": "Duplicate",
        "library.delete": "Delete",
        "library.delete.confirm": "Delete this board?",
        "library.untitled": "Untitled board",
        "library.thumb": "Board thumbnail",
        "empty.open_board": "Open a board",
        "empty.tip.pad": "Apple Pencil draws; one finger pans and selects.",
        "empty.tip.simulator": "Use one finger to draw, two to pan.",
        "onboarding.hint.palette": "Tap a tool to change its settings.",
        "onboarding.hint.undo": "Undo is always one tap away.",
        "onboarding.hint.insert": "Add content from Insert.",
        "onboarding.dismiss": "Got it",
        "warning.replica_missing":
            "Replica sidecar missing; started with a fresh actor.",
        "export.format": "Format",
        "export.area": "Area",
        "export.area.content_bounds": "Content bounds",
        "export.scale": "Scale",
        "export.scale.1x": "1x",
        "export.scale.2x": "2x",
        "export.scale.3x": "3x",
        "export.background": "Background",
        "export.background.canvas": "Canvas",
        "export.background.white": "White",
        "export.cancel": "Cancel",
        "export.disabled.empty": "Nothing to export",
        "export.error.title": "Couldn't export",
        "export.limit_exceeded": "Export exceeds 64 MiB",
    ]
}
