import Metal
import QuartzCore
import simd

/// The Metal renderer for the infinite canvas (`design/46 §6.1`,
/// `design/48 §1.8`).
///
/// The pipeline is the single Solid shader of M2. Vertex layout is the frozen
/// `FfVertex`: 24 bytes, `pos float2 @0`, `width float @8`, `uv float2 @12`,
/// `color uchar4 @20 normalized`. Committed scene items are uploaded into
/// per-object GPU buffers so a dirty update touches only the changed items;
/// the active stroke is uploaded as one whole preview frame drawn last.
final class MetalRenderer {
    /// One uploaded committed-scene item.
    private struct UploadedItem {
        var objectID: ObjIdRef
        var vertices: MTLBuffer
        var indices: MTLBuffer
        var indexCount: Int
    }

    /// One uploaded whole-frame geometry (active stroke).
    private struct UploadedFrame {
        var vertices: MTLBuffer
        var indices: MTLBuffer
        var batches: [CanvasDrawBatch]
        var indexCount: Int
    }

    private let device: MTLDevice
    private let commandQueue: MTLCommandQueue
    private let pipeline: MTLRenderPipelineState
    private let metalLayer: CAMetalLayer
    private let inFlight = DispatchSemaphore(value: 3)

    private var multisampleTexture: MTLTexture?
    private var multisampleSize = CGSize.zero

    private var items: [ObjIdRef: UploadedItem] = [:]
    private var itemOrder: [ObjIdRef] = []
    private var lastGeneration: UInt64?
    private var active: UploadedFrame?

    private static let shaderSource = """
    #include <metal_stdlib>
    using namespace metal;

    struct VertexIn {
        float2 pos    [[attribute(0)]];
        float  width  [[attribute(1)]];
        float2 uv     [[attribute(2)]];
        float4 color  [[attribute(3)]]; // uchar4Normalized arrives as float4
    };

    struct Uniforms {
        float4 transform; // sx, sy, tx, ty
    };

    struct VertexOut {
        float4 position [[position]];
        float4 color;
    };

    vertex VertexOut vs_main(VertexIn in [[stage_in]],
                             constant Uniforms& u [[buffer(1)]]) {
        float2 ndc = float2(in.pos.x * u.transform.x + u.transform.z,
                            in.pos.y * u.transform.y + u.transform.w);
        VertexOut out;
        out.position = float4(ndc, 0.0, 1.0);
        out.color = in.color;
        return out;
    }

    fragment float4 fs_main(VertexOut in [[stage_in]]) {
        return in.color;
    }
    """

    init?(metalLayer: CAMetalLayer) {
        guard let device = MTLCreateSystemDefaultDevice(),
              let commandQueue = device.makeCommandQueue() else {
            return nil
        }
        self.device = device
        self.commandQueue = commandQueue
        self.metalLayer = metalLayer

        metalLayer.device = device
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.framebufferOnly = true
        metalLayer.maximumDrawableCount = 3

        do {
            pipeline = try Self.makePipeline(device: device)
        } catch {
            print("renderer: pipeline creation failed: \(error)")
            return nil
        }
    }

    // MARK: - Geometry updates

    /// Applies a committed scene update. With `fullRebuild == false` only the
    /// items named by `updatedObjectIDs` get new GPU buffers.
    func updateScene(_ update: CanvasSceneUpdate) {
        let frame = update.frame
        let present = Set(frame.items.map(\.objectId))
        if update.fullRebuild || lastGeneration == nil {
            var rebuilt: [ObjIdRef: UploadedItem] = [:]
            for item in frame.items {
                if let uploaded = uploadItem(item, frame: frame) {
                    rebuilt[item.objectId] = uploaded
                }
            }
            items = rebuilt
        } else {
            items = items.filter { present.contains($0.key) }
            let changed = Set(update.updatedObjectIDs)
            for item in frame.items where changed.contains(item.objectId) {
                if let uploaded = uploadItem(item, frame: frame) {
                    items[item.objectId] = uploaded
                } else {
                    items.removeValue(forKey: item.objectId)
                }
            }
        }
        itemOrder = frame.items.map(\.objectId).filter { items[$0] != nil }
        lastGeneration = frame.generation
    }

    /// Replaces the active-stroke preview buffers.
    func updateActive(_ frame: CanvasFrame?) {
        guard let frame, !frame.vertices.isEmpty, !frame.indices.isEmpty,
              let vertices = makeBuffer(frame.vertices),
              let indices = makeBuffer(frame.indices) else {
            active = nil
            return
        }
        active = UploadedFrame(
            vertices: vertices,
            indices: indices,
            batches: frame.batches,
            indexCount: frame.indices.count
        )
    }

    /// Drops cached scene and active GPU buffers.
    func invalidate() {
        items = [:]
        itemOrder = []
        lastGeneration = nil
        active = nil
    }

    private func uploadItem(_ item: CanvasItem, frame: CanvasFrame) -> UploadedItem? {
        guard item.vertexCount > 0, item.indexCount > 0 else { return nil }
        let vertexStart = Int(item.vertexStart)
        let vertexCount = Int(item.vertexCount)
        let indexStart = Int(item.indexStart)
        let indexCount = Int(item.indexCount)
        guard vertexStart + vertexCount <= frame.vertices.count,
              indexStart + indexCount <= frame.indices.count else {
            return nil
        }
        let vertices = Array(frame.vertices[vertexStart..<(vertexStart + vertexCount)])
        let base = UInt32(vertexStart)
        let indices = frame.indices[indexStart..<(indexStart + indexCount)].map { index in
            index >= base ? index - base : index
        }
        guard let vertexBuffer = makeBuffer(vertices),
              let indexBuffer = makeBuffer(indices) else {
            return nil
        }
        return UploadedItem(
            objectID: item.objectId,
            vertices: vertexBuffer,
            indices: indexBuffer,
            indexCount: indices.count
        )
    }

    private func makeBuffer<T>(_ values: [T]) -> MTLBuffer? {
        guard !values.isEmpty else { return nil }
        return values.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return nil }
            return device.makeBuffer(
                bytes: base,
                length: raw.count,
                options: .storageModeShared
            )
        }
    }

    // MARK: - Frame

    /// Encodes and presents one frame into the drawable owned by
    /// `CAMetalDisplayLink` (calling `nextDrawable` would throw). When
    /// provided, `onPresented` runs after the drawable is actually presented
    /// so W1-A can read `CAMetalDrawable.presentedTime`.
    func draw(
        uniforms: SIMD4<Float>,
        drawable: CAMetalDrawable,
        onPresented: ((CAMetalDrawable) -> Void)? = nil
    ) {
        inFlight.wait()

        guard let commandBuffer = commandQueue.makeCommandBuffer() else {
            inFlight.signal()
            return
        }
        guard let multisample = ensureMultisample(
            width: drawable.texture.width,
            height: drawable.texture.height
        ) else {
            inFlight.signal()
            return
        }

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = multisample
        pass.colorAttachments[0].resolveTexture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .multisampleResolve
        pass.colorAttachments[0].clearColor = MTLClearColor(
            red: 0.98,
            green: 0.98,
            blue: 0.965,
            alpha: 1
        )

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else {
            inFlight.signal()
            return
        }
        encoder.setRenderPipelineState(pipeline)
        encoder.setCullMode(.none)
        var uniform = uniforms
        encoder.setVertexBytes(&uniform, length: MemoryLayout<SIMD4<Float>>.stride, index: 1)

        for id in itemOrder {
            guard let item = items[id] else { continue }
            encoder.setVertexBuffer(item.vertices, offset: 0, index: 0)
            encoder.drawIndexedPrimitives(
                type: .triangle,
                indexCount: item.indexCount,
                indexType: .uint32,
                indexBuffer: item.indices,
                indexBufferOffset: 0
            )
        }
        if let active {
            encode(active, with: encoder)
        }
        encoder.endEncoding()

        commandBuffer.present(drawable)
        #if !targetEnvironment(simulator)
        if let onPresented {
            drawable.addPresentedHandler { presented in
                if let drawable = presented as? CAMetalDrawable {
                    onPresented(drawable)
                }
            }
        }
        #else
        _ = onPresented
        #endif
        commandBuffer.addCompletedHandler { [inFlight] _ in
            inFlight.signal()
        }
        commandBuffer.commit()
    }

    private func encode(_ uploaded: UploadedFrame, with encoder: MTLRenderCommandEncoder) {
        encoder.setVertexBuffer(uploaded.vertices, offset: 0, index: 0)
        if uploaded.batches.isEmpty {
            encoder.drawIndexedPrimitives(
                type: .triangle,
                indexCount: uploaded.indexCount,
                indexType: .uint32,
                indexBuffer: uploaded.indices,
                indexBufferOffset: 0
            )
        } else {
            for batch in uploaded.batches where batch.indexCount > 0 {
                encoder.drawIndexedPrimitives(
                    type: .triangle,
                    indexCount: Int(batch.indexCount),
                    indexType: .uint32,
                    indexBuffer: uploaded.indices,
                    indexBufferOffset: Int(batch.indexStart) * MemoryLayout<UInt32>.stride
                )
            }
        }
    }

    private func ensureMultisample(width: Int, height: Int) -> MTLTexture? {
        if let texture = multisampleTexture,
           Int(multisampleSize.width) == width,
           Int(multisampleSize.height) == height {
            return texture
        }
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .bgra8Unorm,
            width: width,
            height: height,
            mipmapped: false
        )
        descriptor.textureType = .type2DMultisample
        descriptor.sampleCount = 4
        descriptor.usage = .renderTarget
        descriptor.storageMode = .private
        guard let texture = device.makeTexture(descriptor: descriptor) else { return nil }
        multisampleTexture = texture
        multisampleSize = CGSize(width: width, height: height)
        return texture
    }

    // MARK: - Pipeline

    private static func makePipeline(device: MTLDevice) throws -> MTLRenderPipelineState {
        let library = try device.makeLibrary(source: shaderSource, options: nil)
        guard let vertexFunction = library.makeFunction(name: "vs_main"),
              let fragmentFunction = library.makeFunction(name: "fs_main") else {
            throw RendererError.shaderFunctionsMissing
        }

        let vertexDescriptor = MTLVertexDescriptor()
        vertexDescriptor.attributes[0].format = .float2
        vertexDescriptor.attributes[0].offset = 0
        vertexDescriptor.attributes[0].bufferIndex = 0
        vertexDescriptor.attributes[1].format = .float
        vertexDescriptor.attributes[1].offset = 8
        vertexDescriptor.attributes[1].bufferIndex = 0
        vertexDescriptor.attributes[2].format = .float2
        vertexDescriptor.attributes[2].offset = 12
        vertexDescriptor.attributes[2].bufferIndex = 0
        vertexDescriptor.attributes[3].format = .uchar4Normalized
        vertexDescriptor.attributes[3].offset = 20
        vertexDescriptor.attributes[3].bufferIndex = 0
        vertexDescriptor.layouts[0].stride = MemoryLayout<CanvasVertex>.stride
        vertexDescriptor.layouts[0].stepFunction = .perVertex

        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.label = "Solid"
        descriptor.vertexFunction = vertexFunction
        descriptor.fragmentFunction = fragmentFunction
        descriptor.vertexDescriptor = vertexDescriptor
        descriptor.rasterSampleCount = 4
        descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
        descriptor.colorAttachments[0].isBlendingEnabled = true
        descriptor.colorAttachments[0].sourceRGBBlendFactor = .sourceAlpha
        descriptor.colorAttachments[0].destinationRGBBlendFactor = .oneMinusSourceAlpha
        descriptor.colorAttachments[0].sourceAlphaBlendFactor = .one
        descriptor.colorAttachments[0].destinationAlphaBlendFactor = .oneMinusSourceAlpha

        return try device.makeRenderPipelineState(descriptor: descriptor)
    }
}

/// Renderer setup failures that are not `MTLDevice` errors.
private enum RendererError: Error {
    case shaderFunctionsMissing
}
