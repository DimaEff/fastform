import Foundation

/// The only surface an external slot implementation receives: `handle(input)`.
///
/// The handler has no document, UI, logger, telemetry or FFI references; it
/// returns requested effects and the host applies them atomically.
protocol SlotHandler<I, O> {
    associatedtype I: SlotInput
    associatedtype O: SlotOutputValue

    func handle(_ input: I) -> Result<SlotOutput<O>, SlotError>
}
