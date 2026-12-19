import Foundation
import Dispatch

/// Monotonic clock used for deadline checks and telemetry durations.
protocol SlotClock: AnyObject {
    func nowNanos() -> UInt64
}

/// Production monotonic clock.
final class MonotonicSlotClock: SlotClock {
    func nowNanos() -> UInt64 {
        DispatchTime.now().uptimeNanoseconds
    }
}

/// Host watchdog boundary. Swift handlers are not preempted in-process; a
/// watchdog that fires maps to `.unresponsive` and discards the result.
protocol SlotWatchdog: AnyObject {
    func arm(deadline: Duration)
    func disarm() -> Bool
}

/// Default honest watchdog: Swift in-process calls are never preempted, so it
/// never fires. `.deadlineExceeded` covers a late return instead.
final class NoopSlotWatchdog: SlotWatchdog {
    func arm(deadline: Duration) {}
    func disarm() -> Bool { false }
}

/// The single host-owned entry point for every slot invocation
/// (`design/48 §3.10`, `§4.7`).
///
/// Each call opens a telemetry span before validation and closes it in a
/// `defer` on every outcome, validates the typed call, checks capability
/// tokens on every invoke, enforces the deadline honestly, validates the
/// output and applies effects atomically through `EffectApplier`.
final class SlotRuntime {
    let telemetry: SlotTelemetry
    let applier: EffectApplier
    let requiredCaps: RequiredCapTable
    let authority: CapabilityAuthority
    let clock: SlotClock
    let watchdog: SlotWatchdog

    init(
        telemetry: SlotTelemetry = SlotTelemetry(),
        document: DocumentEditing,
        ui: SlotUIEffectApplying = NoopSlotUIApplier(),
        requiredCaps: RequiredCapTable = RequiredCapTable(),
        authority: CapabilityAuthority = CapabilityAuthority(),
        clock: SlotClock = MonotonicSlotClock(),
        watchdog: SlotWatchdog = NoopSlotWatchdog()
    ) {
        self.telemetry = telemetry
        self.requiredCaps = requiredCaps
        self.authority = authority
        self.clock = clock
        self.watchdog = watchdog
        self.applier = EffectApplier(
            document: document,
            ui: ui,
            requiredCaps: requiredCaps,
            authority: authority
        )
    }

    func invoke<I: SlotInput, O: SlotOutputValue>(
        _ call: SlotCall<I, O>,
        using handler: some SlotHandler<I, O>
    ) -> Result<SlotOutput<O>, SlotError> {
        let start = clock.nowNanos()
        let draft = telemetry.begin(
            slot: call.slot,
            node: call.node,
            kind: call.kind,
            origin: call.origin,
            deadline: call.deadline,
            inputBytes: call.input.byteCount
        )
        var outcome: SlotOutcome = .internalError
        var outputBytes = 0
        var effectCount = 0
        defer {
            let end = clock.nowNanos()
            let durationUs = end >= start ? (end - start) / 1_000 : 0
            telemetry.finish(
                draft,
                outcome: outcome,
                durationUs: durationUs,
                outputBytes: outputBytes,
                effectCount: effectCount
            )
        }
        func fail(_ error: SlotError) -> Result<SlotOutput<O>, SlotError> {
            outcome = SlotOutcome(error)
            return .failure(error)
        }

        // 1. Validate the typed call before the handler can run.
        if let error = validateCall(call) {
            return fail(error)
        }

        // 2. A revoked or unknown token is denied on every invoke, never
        // cached from a previous call.
        if case .plugin(_, _, let token) = call.origin, let token,
           !authority.isValid(token)
        {
            return fail(.denied)
        }

        // 3. Invoke the handler. Swift is not preempted: the watchdog outcome
        // is reported when the host watchdog fires; a late return is
        // `.deadlineExceeded`.
        watchdog.arm(deadline: call.deadline)
        let handlerResult = handler.handle(call.input)
        let fired = watchdog.disarm()
        let elapsed = clock.nowNanos()
        let elapsedNanos = elapsed >= start ? elapsed - start : 0
        if fired {
            return fail(.unresponsive)
        }
        if elapsedNanos > SlotContractLimits.nanoseconds(call.deadline) {
            return fail(.deadlineExceeded)
        }

        let output: SlotOutput<O>
        switch handlerResult {
        case .failure(let error):
            return fail(error)
        case .success(let value):
            output = value
        }

        // 4. Validate output contract, size and diagnostic bounds.
        outputBytes = output.value.byteCount
        effectCount = output.effects.count
        if let error = validateOutput(call, output: output) {
            return fail(error)
        }

        // 5. Apply all effects atomically; authorization and validation run
        // inside the applier before any mutation.
        switch applier.apply(
            output.effects,
            allowedEffects: call.allowedEffects,
            slot: call.slot,
            kind: call.kind,
            origin: call.origin
        ) {
        case .failure(let error):
            return fail(error)
        case .success(let applied):
            effectCount = applied.effectCount
        }

        outcome = .ok
        return .success(SlotOutput(
            value: output.value,
            effects: output.effects,
            diagnostic: output.diagnostic?.sanitized()
        ))
    }

    private func validateCall<I: SlotInput, O: SlotOutputValue>(
        _ call: SlotCall<I, O>
    ) -> SlotError? {
        guard SlotContractLimits.isValidStableID(call.node) else { return .invalidInput }
        guard call.kind.accepts(slot: call.slot) else { return .invalidInput }
        guard call.input.inputContract == call.kind.inputContract else { return .invalidInput }
        guard call.output == call.kind.outputContract else { return .invalidInput }
        guard SlotContractLimits.isPositive(call.deadline) else { return .invalidInput }
        guard call.input.byteCount >= 0,
              call.input.byteCount <= SlotContractLimits.maxInputBytes
        else { return .invalidInput }
        if let diagnostic = call.diagnostic, !diagnostic.isValid {
            return .invalidInput
        }
        guard requiredCaps.validateAllowedEffects(
            call.allowedEffects,
            slot: call.slot,
            kind: call.kind,
            origin: call.origin
        ) else {
            return .invalidInput
        }
        return nil
    }

    private func validateOutput<I: SlotInput, O: SlotOutputValue>(
        _ call: SlotCall<I, O>,
        output: SlotOutput<O>
    ) -> SlotError? {
        guard output.value.outputContract == call.output else { return .invalidOutput }
        guard output.value.byteCount >= 0,
              output.value.byteCount <= SlotContractLimits.maxOutputBytes
        else { return .invalidOutput }
        if let diagnostic = output.diagnostic, !diagnostic.isValid {
            return .invalidOutput
        }
        return nil
    }
}
