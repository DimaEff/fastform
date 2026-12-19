import Foundation

/// Host-side parameters for one T0 tool session (`ff_tool_begin`).
struct ToolSlotParameters: Equatable, Sendable {
    var selectionMode: UInt32
    var eraserMode: UInt32
    var tolerance: Float
    var reserved: UInt32

    init(selectionMode: UInt32 = 0, eraserMode: UInt32 = 0, tolerance: Float = 0, reserved: UInt32 = 0) {
        self.selectionMode = selectionMode
        self.eraserMode = eraserMode
        self.tolerance = tolerance
        self.reserved = reserved
    }
}

/// Result of ending a T0 tool session.
struct ToolEndResult: Equatable, Sendable {
    var canonicalBytes: [UInt8]
    var selection: SelectionSummary?
}

/// Narrow port over the Rust T0 tool ABI (`ff_tool_*`).
/// Tests provide a fake; `CFFToolABI` in `Shared/FFI` is the production
/// implementation and the only place the C functions are called.
protocol ToolABI: AnyObject {
    func begin(kind: ToolId, params: ToolSlotParameters) throws
    func update(samples: [SlotSample]) throws -> ToolPreview?
    func end() throws -> ToolEndResult
    func cancel()
    func geometry() -> ToolPreview?
}

extension ToolABI {
    func geometry() -> ToolPreview? { nil }
}

/// Host-owned wrapper that turns the Rust T0 tools into a typed `tool`
/// slot handler (`design/48 §4.7`, `§3.10`).
///
/// Rust brush/eraser/selection never implement Swift `Plugin` or
/// `SlotHandler`; the host wraps `ff_tool_*` here. Command effects are never
/// produced by this handler: it only returns previews and an optional final
/// selection (T0 tool requests go through the host).
final class ToolSlotHandler: SlotHandler {
    typealias I = ToolInput
    typealias O = ToolOutput

    private let abi: ToolABI
    private(set) var sessionActive = false
    private(set) var lastCanonicalBytes: [UInt8]?

    init(abi: ToolABI) {
        self.abi = abi
    }

    func handle(_ input: ToolInput) -> Result<SlotOutput<ToolOutput>, SlotError> {
        do {
            switch input.phase {
            case .begin:
                guard !sessionActive else { return .failure(.invalidInput) }
                try abi.begin(
                    kind: input.tool,
                    params: ToolSlotParameters(
                        selectionMode: 0,
                        eraserMode: 0,
                        tolerance: 0,
                        reserved: 0
                    )
                )
                sessionActive = true
                return .success(SlotOutput(value: ToolOutput(preview: nil, selection: nil)))
            case .update, .hover:
                guard sessionActive else { return .failure(.invalidInput) }
                let preview = try abi.update(samples: input.samples)
                return .success(SlotOutput(value: ToolOutput(preview: preview, selection: nil)))
            case .end:
                guard sessionActive else { return .failure(.invalidInput) }
                let result = try abi.end()
                sessionActive = false
                lastCanonicalBytes = result.canonicalBytes
                return .success(SlotOutput(value: ToolOutput(
                    preview: nil,
                    selection: result.selection
                )))
            case .cancel:
                abi.cancel()
                sessionActive = false
                return .success(SlotOutput(value: ToolOutput(preview: nil, selection: nil)))
            }
        } catch let error as SlotError {
            sessionActive = false
            return .failure(error)
        } catch {
            sessionActive = false
            return .failure(.trap)
        }
    }
}
