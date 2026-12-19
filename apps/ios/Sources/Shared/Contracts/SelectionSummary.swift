/// A neutral snapshot of the current selection for presenters and slot state.
struct SelectionSummary: Equatable, Hashable, Sendable {
    var ids: [ObjIdRef]
    var bounds: RectRef?

    static let empty = SelectionSummary()

    init(ids: [ObjIdRef] = [], bounds: RectRef? = nil) {
        self.ids = ids
        self.bounds = bounds
    }

    var count: Int { ids.count }

    var isEmpty: Bool { ids.isEmpty }

    var isSingle: Bool { ids.count == 1 }

    var isMulti: Bool { ids.count > 1 }

    var selected: Bool { !ids.isEmpty }
}
