/// The only place neutral Contracts DTOs are converted to the C ABI types.
///
/// `Shared/Contracts` never imports FFI types; presenters and `EffectApplier`
/// see only the neutral DTOs and this mapping is the sole boundary.
enum FfiMapping {
    /// Converts a neutral id to the C ABI id.
    static func ffObjId(_ id: ObjIdRef) -> FfObjId {
        var value = FfObjId()
        value.actor = id.actor
        value.counter = id.counter
        return value
    }

    /// Converts a C ABI id to the neutral id.
    static func objIdRef(_ id: FfObjId) -> ObjIdRef {
        ObjIdRef(actor: id.actor, counter: id.counter)
    }

    /// Converts a semantic transform intent; unused fields stay zero.
    static func ffTransform(_ intent: TransformIntent) -> FfTransform {
        var value = FfTransform()
        switch intent.kind {
        case .translate:
            value.kind = 0
            value.dx = intent.dx
            value.dy = intent.dy
        case .scale:
            value.kind = 1
            value.sx = intent.sx
            value.sy = intent.sy
            value.pivot_x = intent.pivot?.x ?? 0
            value.pivot_y = intent.pivot?.y ?? 0
        case .rotate:
            value.kind = 2
            value.angle_rad = intent.angle
            value.pivot_x = intent.pivot?.x ?? 0
            value.pivot_y = intent.pivot?.y ?? 0
        case .similarity:
            value.kind = 3
            value.dx = intent.dx
            value.dy = intent.dy
            value.scale = intent.scale
            value.angle_rad = intent.angle
            value.pivot_x = intent.pivot?.x ?? 0
            value.pivot_y = intent.pivot?.y ?? 0
        }
        return value
    }

    /// Converts a neutral arrange request to the C ABI enum value.
    static func ffArrange(_ arrange: ArrangeIntent) -> FfArrange {
        switch arrange {
        case .forward:
            return FF_ARRANGE_FORWARD
        case .backward:
            return FF_ARRANGE_BACKWARD
        case .front:
            return FF_ARRANGE_FRONT
        case .back:
            return FF_ARRANGE_BACK
        }
    }
}
