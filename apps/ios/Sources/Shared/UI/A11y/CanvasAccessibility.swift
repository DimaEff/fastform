import Foundation

/// One exposed accessibility object on the canvas (`design/48 §2.14`,
/// `plan/59` Task 21).
struct CanvasA11yItem: Equatable, Hashable, Sendable {
    var objectID: ObjIdRef
    var a11yID: A11yID
    var label: String
    var role: A11yRole
    var selected: Bool
    var bounds: RectRef?
}

/// Pure model of the canvas accessibility container (`design/48 §2.14`).
///
/// The canvas exposes itself as an `accessibilityContainer` whose elements are
/// the currently selected objects with localized labels and roles; plugins and
/// remote presence cursors are never selectable here (`design/48 §5`).
struct CanvasAccessibilityContainer: Equatable, Sendable {
    static let identifier = A11yID("canvas.surface")
    static let labelKey: I18nKey = "canvas.title"
    static let objectLabelKey: I18nKey = "canvas.object.selected"

    var identifier: A11yID
    var label: String
    var items: [CanvasA11yItem]

    init(
        selection: SelectionSummary,
        locale: UiLocale = .en,
        frames: [ObjIdRef: RectRef] = [:]
    ) {
        self.identifier = Self.identifier ?? A11yID("canvas")!
        self.label = Strings.text(Self.labelKey, locale: locale)
        let baseLabel = Strings.text(Self.objectLabelKey, locale: locale)
        self.items = selection.ids.enumerated().map { index, id in
            let ordinal = index + 1
            return CanvasA11yItem(
                objectID: id,
                a11yID: A11yID("canvas.object.\(ordinal)")!,
                label: "\(baseLabel) \(ordinal)",
                role: .image,
                selected: true,
                bounds: frames[id] ?? selection.bounds
            )
        }
    }

    var isEmpty: Bool { items.isEmpty }
}
