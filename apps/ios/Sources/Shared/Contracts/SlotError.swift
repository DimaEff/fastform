import Foundation

/// Closed slot errors; diagnostics travel separately in `SlotDiagnostic`
/// (`design/48 §3.10`).
///
/// `SlotError` carries no payload or free-form message. Swift handlers are not
/// preempted: `.deadlineExceeded` means the handler returned after its
/// deadline, `.unresponsive` means the host watchdog fired, `.trap` maps an
/// ObjC/WASM trap and `.limit` a resource limit. `fatalError` in a T0 handler
/// is forbidden by the arch-check rule.
enum SlotError: Error, Equatable, Sendable {
    case invalidInput
    case invalidOutput
    case invalidEffect
    case denied
    case deadlineExceeded
    case unresponsive
    case trap
    case limit
    case internalError
}
