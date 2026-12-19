import Foundation

extension ObjIdRef {
    /// The document root sentinel (`ObjId::ROOT`): actor `0`, counter `0`.
    static let root = ObjIdRef(actor: 0, counter: 0)
}

/// The two world-space axes a selection scales along (`design/48 §2.4`).
struct SelectionAxes: Equatable, Sendable {
    var x: PointRef
    var y: PointRef

    static let world = SelectionAxes(
        x: PointRef(x: 1, y: 0),
        y: PointRef(x: 0, y: 1)
    )
}

/// The host-owned selection snapshot: normalized ids, world AABB, handles and
/// the single-selection OBB transform (`design/48 §2.4`, `§4.4`).
///
/// `SelectionModel` is converted from the neutral `SelectionSummary` that
/// `Shared/FFI` fills from `FfSelection`; it never sees an FFI type.
struct SelectionModel: Equatable, Sendable {
    static let maxSelectionIDs = 256
    static let identityTransform: [Float] = [1, 0, 0, 0, 1, 0]

    var ids: [ObjIdRef]
    var bounds: RectRef?
    var handles: [Handle]
    /// `Mat2x3` `[a, b, tx, c, d, ty]`; identity for multi or unknown.
    var transform: [Float]

    static let empty = SelectionModel()

    init(
        ids: [ObjIdRef] = [],
        bounds: RectRef? = nil,
        handles: [Handle] = [],
        transform: [Float] = []
    ) {
        self.ids = ids
        if ids.isEmpty {
            self.bounds = nil
            self.handles = []
            self.transform = []
            return
        }
        let matrix = transform.count == 6 ? transform : Self.identityTransform
        self.bounds = bounds
        self.transform = matrix
        if !handles.isEmpty {
            self.handles = handles
        } else if let bounds {
            self.handles = ids.count == 1
                ? Self.obbHandles(bounds: bounds, transform: matrix)
                : Self.aabbHandles(bounds: bounds)
        } else {
            self.handles = []
        }
    }

    /// Builds the model from the neutral `FfSelection` snapshot.
    init(summary: SelectionSummary) {
        guard !summary.ids.isEmpty else {
            self = .empty
            return
        }
        let handles = summary.handles.compactMap { handle -> Handle? in
            guard let kind = HandleKind(rawValue: handle.kind) else { return nil }
            return Handle(kind: kind, position: handle.position)
        }
        self.init(
            ids: summary.ids,
            bounds: summary.bounds,
            handles: handles,
            transform: summary.transform
        )
    }

    var isEmpty: Bool { ids.isEmpty }

    var isSingle: Bool { ids.count == 1 }

    var isMulti: Bool { ids.count > 1 }

    /// The neutral `SelectionSummary` for `UiState` and slot inputs.
    var summary: SelectionSummary {
        SelectionSummary(
            ids: ids,
            bounds: bounds,
            handles: handles.map { handle in
                SelectionHandleSummary(
                    kind: handle.kind.rawValue,
                    position: handle.position
                )
            },
            transform: transform
        )
    }

    /// World-space outline polygon (OBB corners for single, AABB for multi).
    var outlinePoints: [PointRef] {
        let corners = HandleKind.corners.compactMap { kind in
            handles.first { $0.kind == kind }?.position
        }
        if corners.count == 4 {
            return corners
        }
        guard let bounds else { return [] }
        return [
            PointRef(x: bounds.x + bounds.w, y: bounds.y),
            PointRef(x: bounds.x + bounds.w, y: bounds.y + bounds.h),
            PointRef(x: bounds.x, y: bounds.y + bounds.h),
            PointRef(x: bounds.x, y: bounds.y),
        ]
    }

    /// The axis a drag scales along: OBB axes for a single selection, world
    /// axes for a multi selection.
    var scaleAxes: SelectionAxes {
        guard isSingle, transform.count == 6 else { return .world }
        let a = transform[0]
        let b = transform[1]
        let c = transform[3]
        let d = transform[4]
        let xLength = (a * a + c * c).squareRoot()
        let yLength = (b * b + d * d).squareRoot()
        guard xLength > 0, yLength > 0, xLength.isFinite, yLength.isFinite else {
            return .world
        }
        return SelectionAxes(
            x: PointRef(x: a / xLength, y: c / xLength),
            y: PointRef(x: b / yLength, y: d / yLength)
        )
    }

    /// Returns the first handle whose 44×44 hit target contains `point`.
    func hitHandle(at point: PointRef) -> Handle? {
        handles.reversed().first { $0.contains(point) }
    }

    /// Deduplicates ids and drops descendants whose ancestor is also selected
    /// (`design/48 §4.4`). `parentOf` returns `nil` for the root/unknown.
    static func normalize(
        ids: [ObjIdRef],
        parentOf: (ObjIdRef) -> ObjIdRef?
    ) -> [ObjIdRef] {
        var unique: [ObjIdRef] = []
        for id in ids where id != .root && !unique.contains(id) {
            unique.append(id)
        }
        guard unique.count > 1 else { return unique }
        var selected = Set(unique)
        var normalized: [ObjIdRef] = []
        for id in unique {
            var ancestor = parentOf(id)
            var dropped = false
            var steps = 0
            while let current = ancestor, current != .root, steps < 1024 {
                if selected.contains(current) {
                    dropped = true
                    break
                }
                ancestor = parentOf(current)
                steps += 1
            }
            if !dropped {
                normalized.append(id)
            } else {
                selected.remove(id)
            }
        }
        return normalized
    }

    /// Applies the parent/child normalization while keeping the snapshot.
    func normalized(parentOf: (ObjIdRef) -> ObjIdRef?) -> SelectionModel {
        let normalizedIDs = Self.normalize(ids: ids, parentOf: parentOf)
        if normalizedIDs.isEmpty { return .empty }
        if normalizedIDs == ids { return self }
        var copy = self
        copy.ids = normalizedIDs
        return copy
    }

    // MARK: - Handle geometry

    /// Eight OBB handles around `bounds` mapped by `transform` (same order as
    /// `FfSelection.handles`: N, NE, E, SE, S, SW, W, NW).
    static func obbHandles(bounds: RectRef, transform: [Float]) -> [Handle] {
        let matrix = transform.count == 6 ? transform : identityTransform
        let nw = apply(matrix, PointRef(x: bounds.x, y: bounds.y))
        let ne = apply(matrix, PointRef(x: bounds.x + bounds.w, y: bounds.y))
        let se = apply(
            matrix,
            PointRef(x: bounds.x + bounds.w, y: bounds.y + bounds.h)
        )
        let sw = apply(matrix, PointRef(x: bounds.x, y: bounds.y + bounds.h))
        func midpoint(_ lhs: PointRef, _ rhs: PointRef) -> PointRef {
            PointRef(x: (lhs.x + rhs.x) / 2, y: (lhs.y + rhs.y) / 2)
        }
        return [
            Handle(kind: .north, position: midpoint(nw, ne)),
            Handle(kind: .northEast, position: ne),
            Handle(kind: .east, position: midpoint(ne, se)),
            Handle(kind: .southEast, position: se),
            Handle(kind: .south, position: midpoint(se, sw)),
            Handle(kind: .southWest, position: sw),
            Handle(kind: .west, position: midpoint(sw, nw)),
            Handle(kind: .northWest, position: nw),
        ]
    }

    /// Four AABB corner handles (NE, SE, SW, NW) matching `FfSelection.handles`
    /// for a multi selection.
    static func aabbHandles(bounds: RectRef) -> [Handle] {
        [
            Handle(kind: .northEast, position: PointRef(x: bounds.x + bounds.w, y: bounds.y)),
            Handle(
                kind: .southEast,
                position: PointRef(x: bounds.x + bounds.w, y: bounds.y + bounds.h)
            ),
            Handle(
                kind: .southWest,
                position: PointRef(x: bounds.x, y: bounds.y + bounds.h)
            ),
            Handle(kind: .northWest, position: PointRef(x: bounds.x, y: bounds.y)),
        ]
    }

    private static func apply(_ matrix: [Float], _ point: PointRef) -> PointRef {
        PointRef(
            x: matrix[0] * point.x + matrix[1] * point.y + matrix[2],
            y: matrix[3] * point.x + matrix[4] * point.y + matrix[5]
        )
    }
}

/// The boundary `CanvasPresenter` drives for selection gestures and edit
/// commands (`plan/59` Task 15). `SelectionPresenter` in `Features/Tools`
/// implements it; `Features/Drawing` depends only on this Entities protocol.
protocol SelectionControlling: AnyObject {
    var selection: SelectionModel { get }
    var mode: SelectionMode { get }
    var preview: SelectionPreview { get }
    var pendingDelete: [ObjIdRef]? { get }

    func selectMode(_ mode: SelectionMode)
    func updateInputKind(_ kind: SelectionInputKind)

    func begin(at point: PointRef, inputKind: SelectionInputKind?) throws
    func update(samples: [SlotSample]) throws -> SelectionPreview
    func end() throws -> SelectionModel
    func cancel()

    func commitTransform(_ delta: TransformDelta, for model: SelectionModel?) -> SelectionEditOutcome
    func group(_ ids: [ObjIdRef]?) -> SelectionEditOutcome
    func ungroup(_ id: ObjIdRef?) -> SelectionEditOutcome
    func arrange(_ op: ArrangeIntent, ids: [ObjIdRef]?) -> SelectionEditOutcome

    func requestDelete(ids: [ObjIdRef]?) -> SelectionEditOutcome
    func confirmDelete() -> SelectionEditOutcome
    func cancelDelete()
}
