import Foundation

/// The eight directional handle kinds (`FfHandleKind`, `design/49 §4`).
///
/// The raw values match the C ABI and the order of `FfSelection.handles`:
/// N, NE, E, SE, S, SW, W, NW.
enum HandleKind: UInt32, CaseIterable, Equatable, Hashable, Sendable {
    case north = 0
    case northEast = 1
    case east = 2
    case southEast = 3
    case south = 4
    case southWest = 5
    case west = 6
    case northWest = 7

    /// Corner handles of a multi-selection AABB.
    static let corners: [HandleKind] = [.northEast, .southEast, .southWest, .northWest]

    var isCorner: Bool {
        switch self {
        case .northEast, .southEast, .southWest, .northWest: true
        default: false
        }
    }
}

/// One selection handle in world coordinates (`design/48 §2.4`).
///
/// Every handle owns a 44×44 pt minimum hit target centred on its position;
/// the overlay never intercepts input outside those squares.
struct Handle: Equatable, Hashable, Sendable {
    /// The minimum touch target edge (`design/48 §2.4`, `§3.8` `hit.min`).
    static let minimumHitTarget: Float = 44

    var kind: HandleKind
    var position: PointRef

    init(kind: HandleKind, position: PointRef) {
        self.kind = kind
        self.position = position
    }

    /// The 44×44 pt world-space hit target centred on `position`.
    var hitRect: RectRef {
        let half = Self.minimumHitTarget / 2
        return RectRef(
            x: position.x - half,
            y: position.y - half,
            w: Self.minimumHitTarget,
            h: Self.minimumHitTarget
        )
    }

    /// True when `point` lies inside this handle's minimum hit target.
    func contains(_ point: PointRef) -> Bool {
        let rect = hitRect
        return point.x >= rect.x && point.x <= rect.x + rect.w
            && point.y >= rect.y && point.y <= rect.y + rect.h
    }
}
