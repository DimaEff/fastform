import Dispatch
import Foundation

/// Process-owned acceptance probe wrapper (`design/50 §12.2–12.3`).
///
/// The probe is active only in explicit acceptance mode, signalled by
/// `FASTFORM_ACCEPTANCE=1` or the `--acceptance` launch argument. Normal app
/// runs use `.inactive` and never create `metrics.csv`. The wrapper serializes
/// all probe mutations and flushes buffered rows after probe events and on
/// scene background/termination; failed writes stay silent and local.
final class AcceptanceHarness {
    enum Mode: Equatable {
        case inactive
        case active(AcceptanceW1AScope)
    }

    static let acceptanceEnvironmentKey = "FASTFORM_ACCEPTANCE"
    static let w1aScopeEnvironmentKey = "FASTFORM_W1A_SCOPE"
    static let acceptanceArgument = "--acceptance"

    static let inactive = AcceptanceHarness(mode: .inactive)

    private let lock = NSRecursiveLock()
    private let mode: Mode
    private let clock: () -> UInt64
    private var probe: AcceptanceProbe?
    private var w1aScope: AcceptanceW1AScope?

    private var launchBegan = false
    private var firstFrameMarked = false
    private var activationBegan = false
    private var activationReadyPending = false
    private var activationRecorded = false
    private var firstInkRecorded = false

    /// Resolves the explicit opt-in. Any invalid W1-A scope fails closed to
    /// `.inactive` instead of silently recording an unconfigured scope.
    static func resolveMode(
        environment: [String: String],
        arguments: [String]
    ) -> Mode {
        let optedIn = environment[acceptanceEnvironmentKey] == "1"
            || arguments.contains(acceptanceArgument)
        guard optedIn else { return .inactive }
        let requestedScope = environment[w1aScopeEnvironmentKey]
            ?? AcceptanceW1AScope.cold.rawValue
        guard let scope = AcceptanceW1AScope(rawValue: requestedScope) else {
            return .inactive
        }
        return .active(scope)
    }

    static func processDefault(
        processInfo: ProcessInfo = .processInfo
    ) -> AcceptanceHarness {
        AcceptanceHarness(
            mode: resolveMode(
                environment: processInfo.environment,
                arguments: processInfo.arguments
            )
        )
    }

    init(
        mode: Mode,
        directory: URL? = nil,
        fileManager: FileManager = .default,
        target: String? = nil,
        clock: @escaping () -> UInt64 = {
            DispatchTime.now().uptimeNanoseconds
        },
        emit: ((AcceptanceSignpostRecord) -> Void)? = nil
    ) {
        self.mode = mode
        self.clock = clock
        switch mode {
        case .inactive:
            probe = nil
            w1aScope = nil
        case .active(let scope):
            let resolvedEmit = emit ?? { record in
                switch record.kind {
                case .diagnostic(let diagnostic):
                    Signposts.event(diagnostic)
                case .metric(let metric):
                    Signposts.event(metric)
                }
            }
            probe = AcceptanceProbe(
                target: target,
                directory: directory,
                fileManager: fileManager,
                clock: clock,
                emit: resolvedEmit
            )
            w1aScope = scope
        }
    }

    var isActive: Bool {
        withLock { probe != nil }
    }

    var activeW1AScope: AcceptanceW1AScope? {
        withLock { w1aScope }
    }

    /// Starts the launch interval once; this is the earliest startup point
    /// available from the app shell (process-start time is not observable).
    func beginLaunch() {
        withLock {
            guard mode.isActive, !launchBegan, var probe = self.probe else { return }
            launchBegan = true
            probe.beginLaunch()
            self.probe = probe
        }
    }

    /// Marks the first actually presented frame once and records W8 cold
    /// start when a launch start was observed.
    func markFirstFrame() {
        withLock {
            guard !firstFrameMarked, var probe = self.probe else { return }
            firstFrameMarked = true
            probe.markFirstFrame()
            self.probe = probe
            flushLocked(probe)
        }
    }

    /// Starts the W8 activation interval on the first scene activation.
    func beginActivation() {
        withLock {
            guard !activationBegan, !activationRecorded, var probe = self.probe else { return }
            probe.beginActivation()
            activationBegan = true
            if activationReadyPending {
                activationReadyPending = false
                probe.markActivated()
                activationRecorded = true
                flushLocked(probe)
            }
            self.probe = probe
        }
    }

    /// Marks the UI usable. If the ready callback arrives before activation,
    /// the activation is recorded when `beginActivation` runs.
    func markActivated() {
        withLock {
            guard !activationRecorded, var probe = self.probe else { return }
            guard activationBegan else {
                activationReadyPending = true
                return
            }
            probe.markActivated()
            self.probe = probe
            activationRecorded = true
            flushLocked(probe)
        }
    }

    /// Records the first stroke's ink presentation once, measured from the
    /// first activation.
    func markFirstInk() {
        withLock {
            guard activationBegan, !firstInkRecorded, var probe = self.probe else { return }
            firstInkRecorded = true
            probe.markFirstInk()
            self.probe = probe
            flushLocked(probe)
        }
    }

    func recordW1ALatency(deliveredTouchNs: UInt64, presentedNs: UInt64) {
        withLock {
            guard let scope = self.w1aScope, var probe = self.probe else { return }
            probe.recordW1ALatency(
                deliveredTouchNs: deliveredTouchNs,
                presentedNs: presentedNs,
                scope: scope
            )
            self.probe = probe
            flushLocked(probe)
        }
    }

    func recordRestyle(startNs: UInt64, endNs: UInt64) {
        withLock {
            guard var probe = self.probe else { return }
            probe.recordRestyle(startNs: startNs, endNs: endNs)
            self.probe = probe
            flushLocked(probe)
        }
    }

    func recordPreviewReplay(startNs: UInt64, endNs: UInt64, samples: Int) {
        guard (1...StrokePreviewScratch.maxSamples).contains(samples) else {
            return
        }
        withLock {
            guard var probe = self.probe else { return }
            probe.recordPreviewReplay(
                startNs: startNs,
                endNs: endNs,
                samples: samples
            )
            self.probe = probe
            flushLocked(probe)
        }
    }

    func recordImportFinish(startNs: UInt64, endNs: UInt64) {
        withLock {
            guard var probe = self.probe else { return }
            probe.recordImportFinish(startNs: startNs, endNs: endNs)
            self.probe = probe
            flushLocked(probe)
        }
    }

    /// Begins timing an instrumented call only when acceptance mode is active.
    func beginMeasurement() -> UInt64? {
        withLock {
            guard probe != nil else { return nil }
            return clock()
        }
    }

    /// Ends a timing started by `beginMeasurement`; returns `nil` when inactive.
    func timestamp() -> UInt64? {
        withLock {
            guard probe != nil else { return nil }
            return clock()
        }
    }

    /// Flushes buffered rows; storage failures are intentionally silent.
    func flush() {
        withLock {
            guard let probe = self.probe else { return }
            flushLocked(probe)
        }
    }

    private func flushLocked(_ probe: AcceptanceProbe) {
        do {
            try probe.flush()
        } catch {
            // Failed writes stay silent/local; no UI or network reporting.
        }
    }

    private func withLock<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }
}

private extension AcceptanceHarness.Mode {
    var isActive: Bool {
        if case .active = self { return true }
        return false
    }
}
