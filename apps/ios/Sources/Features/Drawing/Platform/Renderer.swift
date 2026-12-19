import Metal
import QuartzCore
import simd

/// The single Solid pipeline of the M2 demo (`design/46 §6.1`).
///
/// Vertex layout is the frozen `FfVertex`: 24 bytes, `pos float2 @0`,
/// `width float @8`, `uv float2 @12`, `color uchar4 @20 normalized`. The
/// renderer knows nothing about the document; it draws the copied batches the
/// bridge hands it.
final class Renderer {
    /// One uploaded geometry snapshot with its draw batches.
    private struct Uploaded {
        var vertices: MTLBuffer
        var indices: MTLBuffer
        var batches: [FfDrawBatch]
        var indexCount: Int
    }

    private let device: MTLDevice
    private let commandQueue: MTLCommandQueue
    private let pipeline: MTLRenderPipelineState
    private let metalLayer: CAMetalLayer
    private let inFlight = DispatchSemaphore(value: 3)

    private var multisampleTexture: MTLTexture?
    private var multisampleSize = CGSize.zero

    private var scene: Uploaded?
    private var active: Uploaded?

    /// The shader source compiled at startup.
    ///
    /// Compiling from source keeps the xcodegen project free of a `.metal`
    /// build rule; the pipeline is created once, before the first frame.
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

    /// Replaces the committed-scene buffers. The previous buffers stay alive
    /// until the GPU finishes the command buffers that reference them.
    func updateScene(_ geometry: SceneGeometry) {
        scene = upload(geometry)
    }

    /// Replaces the active-stroke buffers (called once per frame while the
    /// Pencil is down).
    func updateActive(_ geometry: SceneGeometry?) {
        guard let geometry else {
            active = nil
            return
        }
        active = upload(geometry)
    }

    private func upload(_ geometry: SceneGeometry) -> Uploaded? {
        guard !geometry.vertices.isEmpty, !geometry.indices.isEmpty else { return nil }
        guard let vertexBuffer = geometry.vertices.withUnsafeBytes({ bytes in
            device.makeBuffer(bytes: bytes.baseAddress!, length: bytes.count, options: .storageModeShared)
        }) else { return nil }
        guard let indexBuffer = geometry.indices.withUnsafeBytes({ bytes in
            device.makeBuffer(bytes: bytes.baseAddress!, length: bytes.count, options: .storageModeShared)
        }) else { return nil }
        return Uploaded(
            vertices: vertexBuffer,
            indices: indexBuffer,
            batches: geometry.batches,
            indexCount: geometry.indices.count
        )
    }

    // MARK: - Frame

    /// Encodes and presents one frame into the drawable owned by
    /// `CAMetalDisplayLink` (calling `nextDrawable` would throw).
    func draw(uniforms: SIMD4<Float>, drawable: CAMetalDrawable) {
        inFlight.wait()

        guard let commandBuffer = commandQueue.makeCommandBuffer() else {
            inFlight.signal()
            return
        }
        guard let multisample = ensureMultisample(width: drawable.texture.width,
                                                  height: drawable.texture.height) else {
            inFlight.signal()
            return
        }

        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = multisample
        pass.colorAttachments[0].resolveTexture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .multisampleResolve
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0.98, green: 0.98, blue: 0.965, alpha: 1)

        guard let encoder = commandBuffer.makeRenderCommandEncoder(descriptor: pass) else {
            inFlight.signal()
            return
        }
        encoder.setRenderPipelineState(pipeline)
        encoder.setCullMode(.none)
        var uniform = uniforms
        encoder.setVertexBytes(&uniform, length: MemoryLayout<SIMD4<Float>>.stride, index: 1)

        if let scene {
            encode(scene, with: encoder)
        }
        // The active stroke is drawn last, over the committed document.
        if let active {
            encode(active, with: encoder)
        }
        encoder.endEncoding()

        commandBuffer.present(drawable)
        commandBuffer.addCompletedHandler { [inFlight] _ in
            inFlight.signal()
        }
        commandBuffer.commit()
    }

    private func encode(_ uploaded: Uploaded, with encoder: MTLRenderCommandEncoder) {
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
            for batch in uploaded.batches where batch.index_count > 0 {
                encoder.drawIndexedPrimitives(
                    type: .triangle,
                    indexCount: Int(batch.index_count),
                    indexType: .uint32,
                    indexBuffer: uploaded.indices,
                    indexBufferOffset: Int(batch.index_start) * MemoryLayout<UInt32>.stride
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
        vertexDescriptor.layouts[0].stride = MemoryLayout<FfVertex>.stride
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
