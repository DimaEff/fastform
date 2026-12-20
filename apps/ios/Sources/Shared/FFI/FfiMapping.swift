/// The only place neutral Contracts DTOs are converted to the C ABI types.
///
/// `Shared/Contracts` never imports FFI types; presenters and `EffectApplier`
/// see only the neutral DTOs and this mapping is the sole boundary.
enum FfiMapping {
    // MARK: - Scene frames

    /// Converts one C vertex to the neutral 24-byte vertex layout.
    static func canvasVertex(_ vertex: FfVertex) -> CanvasVertex {
        CanvasVertex(
            x: vertex.pos.0,
            y: vertex.pos.1,
            width: vertex.width,
            u: vertex.uv.0,
            v: vertex.uv.1,
            color: vertex.color
        )
    }

    /// Converts one C draw batch to the neutral batch.
    static func canvasBatch(_ batch: FfDrawBatch) -> CanvasDrawBatch {
        CanvasDrawBatch(
            indexStart: batch.index_start,
            indexCount: batch.index_count,
            z: batch.z,
            pipeline: batch.pipeline
        )
    }

    /// Converts one v2 scene item to the neutral item.
    static func canvasItem(_ item: FfSceneItem) -> CanvasItem {
        CanvasItem(
            objectId: objIdRef(item.object_id),
            kind: item.kind,
            pipeline: item.pipeline,
            textureIndex: item.texture_index,
            z: item.z,
            vertexStart: item.vertex_start,
            vertexCount: item.vertex_count,
            indexStart: item.index_start,
            indexCount: item.index_count,
            boundsWorld: RectRef(
                x: item.bounds_world.0,
                y: item.bounds_world.1,
                w: item.bounds_world.2,
                h: item.bounds_world.3
            )
        )
    }

    /// Converts one texture reference to the neutral reference.
    static func canvasTexture(_ texture: FfResourceRef) -> CanvasTextureRef {
        let id = withUnsafeBytes(of: texture.id) { Array($0) }
        let length = min(Int(texture.media_type_len), 64)
        let mediaBytes = withUnsafeBytes(of: texture.media_type) { raw in
            Array(raw.prefix(length))
        }
        return CanvasTextureRef(
            id: id,
            mediaType: String(decoding: mediaBytes, as: UTF8.self),
            width: texture.width,
            height: texture.height
        )
    }

    /// Copies one borrowed geometry view (stroke/active geometry) into a
    /// neutral frame.
    static func canvasFrame(_ view: FfGeometryView) -> CanvasFrame {
        var vertices: [CanvasVertex] = []
        if let base = view.vertices, view.vertex_count > 0 {
            vertices = UnsafeBufferPointer(start: base, count: view.vertex_count)
                .map(canvasVertex)
        }
        var indices: [UInt32] = []
        if let base = view.indices, view.index_count > 0 {
            indices = Array(UnsafeBufferPointer(start: base, count: view.index_count))
        }
        var batches: [CanvasDrawBatch] = []
        if let base = view.batches, view.batch_count > 0 {
            batches = UnsafeBufferPointer(start: base, count: view.batch_count)
                .map(canvasBatch)
        }
        return CanvasFrame(
            vertices: vertices,
            indices: indices,
            batches: batches,
            items: [],
            textures: [],
            bounds: RectRef(
                x: view.bounds_xywh.0,
                y: view.bounds_xywh.1,
                w: view.bounds_xywh.2,
                h: view.bounds_xywh.3
            ),
            generation: 0,
            fullRebuild: false
        )
    }

    /// Copies one borrowed v2 scene view into a neutral frame.
    static func canvasFrame(_ view: FfSceneView) -> CanvasFrame {
        var vertices: [CanvasVertex] = []
        if let base = view.vertices, view.vertex_count > 0 {
            vertices = UnsafeBufferPointer(start: base, count: view.vertex_count)
                .map(canvasVertex)
        }
        var indices: [UInt32] = []
        if let base = view.indices, view.index_count > 0 {
            indices = Array(UnsafeBufferPointer(start: base, count: view.index_count))
        }
        var batches: [CanvasDrawBatch] = []
        if let base = view.batches, view.batch_count > 0 {
            batches = UnsafeBufferPointer(start: base, count: view.batch_count)
                .map(canvasBatch)
        }
        var items: [CanvasItem] = []
        if let base = view.items, view.item_count > 0 {
            items = UnsafeBufferPointer(start: base, count: view.item_count)
                .map(canvasItem)
        }
        var textures: [CanvasTextureRef] = []
        if let base = view.textures, view.texture_count > 0 {
            textures = UnsafeBufferPointer(start: base, count: view.texture_count)
                .map(canvasTexture)
        }
        return CanvasFrame(
            vertices: vertices,
            indices: indices,
            batches: batches,
            items: items,
            textures: textures,
            bounds: RectRef(
                x: view.bounds_xywh.0,
                y: view.bounds_xywh.1,
                w: view.bounds_xywh.2,
                h: view.bounds_xywh.3
            ),
            generation: view.generation,
            fullRebuild: view.full_rebuild != 0
        )
    }

    // MARK: - Editing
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

    // MARK: - M5 resources, styles, samples

    /// Converts a neutral brush reference to the C ABI id; `version` is
    /// `major.minor.patch`.
    static func ffBrushId(_ brush: BrushRef) -> FfBrushId? {
        let idBytes = Array(brush.id.utf8)
        let parts = brush.version.split(separator: ".").map { UInt16($0) }
        guard !idBytes.isEmpty, idBytes.count <= 96,
              parts.count == 3,
              let major = parts[0], let minor = parts[1], let patch = parts[2]
        else {
            return nil
        }
        var raw = FfBrushId()
        raw.id_len = UInt32(idBytes.count)
        raw.version.major = major
        raw.version.minor = minor
        raw.version.patch = patch
        raw.version._pad = 0
        withUnsafeMutableBytes(of: &raw.id) { destination in
            idBytes.withUnsafeBytes { source in
                destination.copyMemory(from: source)
            }
        }
        return raw
    }

    /// Validates a 32-byte content address for the C ABI.
    static func ffResourceId(_ resource: ResourceIdRef) -> [UInt8]? {
        resource.bytes.count == 32 ? resource.bytes : nil
    }

    /// Copies 32 ABI bytes into the neutral content address.
    static func resourceIdRef(_ bytes: [UInt8]) -> ResourceIdRef {
        ResourceIdRef(bytes: Array(bytes.prefix(32)))
    }

    /// Converts the neutral embedded insert spec to its C struct, 172 bytes.
    static func ffEmbeddedInsert(_ spec: EmbeddedInsertSpec) -> FfEmbeddedInsert? {
        guard let resource = ffResourceId(spec.resourceId) else { return nil }
        let mediaBytes = Array(spec.mediaType.utf8)
        guard !mediaBytes.isEmpty, mediaBytes.count <= 64 else { return nil }
        let posterBytes: [UInt8]?
        if let posterId = spec.posterId {
            guard let bytes = ffResourceId(posterId) else { return nil }
            posterBytes = bytes
        } else {
            posterBytes = nil
        }
        var value = FfEmbeddedInsert()
        value.struct_version = 1
        value.media_type_len = UInt32(mediaBytes.count)
        value.has_resource = 1
        value.has_poster = posterBytes == nil ? 0 : 1
        value.natural_wh = (spec.naturalWidth, spec.naturalHeight)
        value.frame_xywh = (spec.frame.x, spec.frame.y, spec.frame.w, spec.frame.h)
        value.reserved = 0
        withUnsafeMutableBytes(of: &value.media_type) { destination in
            mediaBytes.withUnsafeBytes { source in
                destination.baseAddress?.copyMemory(from: source.baseAddress!, byteCount: source.count)
            }
        }
        withUnsafeMutableBytes(of: &value.resource_id) { destination in
            resource.withUnsafeBytes { source in
                destination.baseAddress?.copyMemory(from: source.baseAddress!, byteCount: 32)
            }
        }
        if let posterBytes {
            withUnsafeMutableBytes(of: &value.poster_id) { destination in
                posterBytes.withUnsafeBytes { source in
                    destination.baseAddress?.copyMemory(
                        from: source.baseAddress!,
                        byteCount: 32
                    )
                }
            }
        }
        return value
    }

    /// Converts one neutral input sample to its 32-byte C layout; `_reserved`
    /// is always zero.
    static func ffSample(_ sample: SlotSample) -> FfSample {
        var value = FfSample()
        value.x = sample.x
        value.y = sample.y
        value.pressure = sample.pressure
        value.tilt_x = sample.tiltX
        value.tilt_y = sample.tiltY
        value._reserved = 0
        value.t_micros = sample.tMicros
        return value
    }

    // MARK: - Selection

    /// Copies one `FfSelection` into the neutral Contracts snapshot: ids,
    /// world AABB, handles and the single-selection `Mat2x3`.
    ///
    /// The C struct is read through its frozen field offsets in place; the
    /// fixed-size arrays are never loaded as Swift tuples.
    static func selectionSummary(_ selection: UnsafePointer<FfSelection>) -> SelectionSummary {
        let base = UnsafeRawPointer(selection)
        let idCount = min(Int(selection.pointee.id_count), 256)
        let idsOffset = MemoryLayout<FfSelection>.offset(of: \.ids) ?? 8
        let idsBase = base.advanced(by: idsOffset).assumingMemoryBound(to: FfObjId.self)
        let ids = UnsafeBufferPointer(start: idsBase, count: idCount).map(objIdRef)

        let handleCount = min(Int(selection.pointee.handle_count), 8)
        let handlesOffset = MemoryLayout<FfSelection>.offset(of: \.handles) ?? 4112
        let handlesBase = base.advanced(by: handlesOffset)
            .assumingMemoryBound(to: FfSelectionHandle.self)
        let handles = UnsafeBufferPointer(start: handlesBase, count: handleCount).map { handle in
            SelectionHandleSummary(
                kind: handle.kind,
                position: PointRef(x: handle.x, y: handle.y)
            )
        }

        let boundsOffset = MemoryLayout<FfSelection>.offset(of: \.bounds_world) ?? 4240
        let boundsBase = base.advanced(by: boundsOffset).assumingMemoryBound(to: Float.self)
        let bounds = RectRef(
            x: boundsBase[0],
            y: boundsBase[1],
            w: boundsBase[2],
            h: boundsBase[3]
        )

        let transformOffset = MemoryLayout<FfSelection>.offset(of: \.transform) ?? 4256
        let transformBase = base.advanced(by: transformOffset).assumingMemoryBound(to: Float.self)
        let transform = Array(UnsafeBufferPointer(start: transformBase, count: 6))

        return SelectionSummary(
            ids: ids,
            bounds: bounds,
            handles: handles,
            transform: transform
        )
    }
}
