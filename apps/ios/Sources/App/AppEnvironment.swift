import Foundation
#if canImport(MetricKit)
import MetricKit
#endif

/// Process-wide services and environment shared by the app shell
/// (`plan/59` Task 10, `design/50 §11.2`).
final class AppEnvironment {
    /// UI language selected at launch; Settings persists the choice in Task 19.
    var locale: UiLocale

    let acceptance: AcceptanceHarness
    let crashWriter: CrashLogWriter
    let crashCoordinator: CrashLifecycleCoordinator

    private let saveHookBox = LifecycleSaveHookBox()
    private let registerMetricKit: Bool
    private var metricKitSubscriber: AnyObject?
    private var started = false

    init(
        locale: UiLocale = .en,
        acceptance: AcceptanceHarness = .processDefault(),
        rootURL: URL = CrashLogWriter.defaultRootURL(),
        crashStorage: CrashLogStorage = LocalCrashLogStorage(),
        clock: CrashClock = SystemClock(),
        context: CrashContext = .current(),
        bootID: String = UUID().uuidString,
        registerMetricKit: Bool = true
    ) {
        self.locale = locale
        self.acceptance = acceptance
        self.registerMetricKit = registerMetricKit
        let writer = CrashLogWriter(rootURL: rootURL, storage: crashStorage)
        crashWriter = writer
        let saveHookBox = saveHookBox
        crashCoordinator = CrashLifecycleCoordinator(
            writer: writer,
            clock: clock,
            context: context,
            bootID: bootID,
            saveHook: { saveHookBox.call() }
        )
    }

    /// Earliest app-shell startup point: starts the launch measurement,
    /// consumes a pending exception marker, performs unclean-exit detection
    /// and registers MetricKit diagnostic delivery. Idempotent.
    func start() {
        guard !started else { return }
        started = true
        acceptance.beginLaunch()
        _ = crashCoordinator.capture.recordExceptionMarker()
        crashCoordinator.record(.launch)
        registerMetricKitIfNeeded()
    }

    func documentSessionOpened(saveHook: @escaping () -> Bool) {
        saveHookBox.set(saveHook)
        crashCoordinator.record(.documentOpened)
    }

    func documentSessionClosed() {
        crashCoordinator.record(.documentClosed)
        saveHookBox.clear()
    }

    func sceneDidEnterBackground() {
        crashCoordinator.record(.sceneDidEnterBackground)
        acceptance.flush()
    }

    func sceneWillEnterForeground() {
        crashCoordinator.record(.sceneWillEnterForeground)
    }

    func sceneDidBecomeActive() {
        crashCoordinator.record(.sceneDidBecomeActive)
        acceptance.beginActivation()
    }

    func willTerminate() {
        crashCoordinator.record(.willTerminate)
        acceptance.flush()
    }

    /// Test seam for driving coordinator transitions without UIKit.
    func record(_ event: LifecycleEvent) {
        crashCoordinator.record(event)
    }

    private func registerMetricKitIfNeeded() {
        guard registerMetricKit else { return }
        #if canImport(MetricKit)
        let subscriber = CrashMetricKitSubscriber(capture: crashCoordinator.capture)
        MXMetricManager.shared.add(subscriber)
        metricKitSubscriber = subscriber
        #endif
    }
}

/// Lock-protected current document save hook. Coordinator events are
/// main-thread driven today, but the box keeps closure replacement safe.
private final class LifecycleSaveHookBox {
    private let lock = NSLock()
    private var hook: (() -> Bool)?

    func set(_ hook: @escaping () -> Bool) {
        lock.lock()
        self.hook = hook
        lock.unlock()
    }

    func clear() {
        lock.lock()
        hook = nil
        lock.unlock()
    }

    func call() -> Bool {
        lock.lock()
        let hook = self.hook
        lock.unlock()
        return hook?() ?? true
    }
}
