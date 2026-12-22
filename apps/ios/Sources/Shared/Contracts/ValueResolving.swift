/// Neutral value resolution for interactive leaf bindings (`design/50 §10.1`,
/// `§10.2`). Presenters provide values; the renderer never reads FFI state.
protocol ValueResolving {
    func value(for ref: ValueRef) -> ControlValue?
    func isEnabled(_ ref: ValueRef) -> Bool
    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool
}

/// Sink for interactive value changes emitted by leaf controls.
protocol ControlEventSink {
    func send(_ event: ControlEvent)
}

/// One interactive control event: draft updates on change, commit on end.
enum ControlEvent: Equatable, Sendable {
    case setControlValue(ref: ValueRef, value: ControlValue)
    case controlEnded(ref: ValueRef)
}

/// Default resolver used when no host values are injected (`design/50 §10.1`).
/// Every lookup fails closed: no value, disabled, nothing selected.
struct EmptyValueResolver: ValueResolving {
    func value(for ref: ValueRef) -> ControlValue? { nil }
    func isEnabled(_ ref: ValueRef) -> Bool { false }
    func isSelected(_ option: SegmentedValue, for ref: ValueRef) -> Bool { false }
}

/// Default no-op sink for interactive control events.
struct NoopControlEventSink: ControlEventSink {
    func send(_ event: ControlEvent) {}
}
