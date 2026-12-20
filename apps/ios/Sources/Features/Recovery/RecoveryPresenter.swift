import Combine
import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// The P7a start gate (`plan/59-m4-ui.md`, `design/48 §1.7`, ADR-0003).
///
/// `plan/milestones/M3.md` is `status: review` (not signed). Under alternative
/// (B), ADR-0003 fixed the `fastform.boot-report/1` shape and the committed
/// pinned fixture, so the recovery screen uses that pinned fixture instead of
/// the live store until the M3 package is accepted. `current` records the
/// honest pre-gate state; it does not claim M3 is signed.
enum P7aGate: Equatable, Sendable {
    case m3Review
    case m3Accepted

    /// `plan/milestones/M3.md` remains `status: review`.
    static let current: P7aGate = .m3Review

    var acceptsLiveStore: Bool { self == .m3Accepted }
}

/// Pasteboard seam so recovery copy behavior is host-testable and no UIKit
/// dependency leaks into presenter tests.
protocol RecoveryClipboard: AnyObject {
    func copy(_ text: String)
}

/// Production pasteboard; a no-op on host platforms without UIKit.
final class SystemRecoveryClipboard: RecoveryClipboard {
    func copy(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #endif
    }
}

/// One rendered detail row in the recovery screen.
struct RecoveryDetailRow: Equatable, Sendable {
    let id: String
    let text: String
}

/// Pure presentation model of the recovery screen; the SwiftUI screen renders
/// exactly these localized strings and controls.
struct RecoveryScreenContent: Equatable, Sendable {
    let titleKey: I18nKey
    let outcomeToken: String
    let outcomeText: String
    let reasonLabelKey: I18nKey
    let reasonToken: String
    let reasonText: String
    let readOnlyKey: I18nKey
    let detailsLabelKey: I18nKey
    let copyDiagnosticsLabelKey: I18nKey
    let detailRows: [RecoveryDetailRow]
    /// Non-mutating information/copy controls (details and copy diagnostics).
    let controlKeys: [I18nKey]
    /// D5(a) renders no Retry/Rollback/Disable controls; always empty.
    let actionKeys: [I18nKey]
}

/// Presentation state of the read-only recovery screen (`plan/59` Task 19,
/// `design/48 §1.7`, `§2.7`, D5(a), ADR-0003).
///
/// The presenter renders the store's `outcome`/`reason`/details verbatim and
/// never re-derives policy from arrays or actions. Under D5(a) it exposes no
/// action buttons (not even disabled) and "Copy diagnostics" copies the exact
/// store-rendered JSON bytes validated by `BootReport` (no raw paths or
/// secrets). Before the M3 gate the pinned fixture is the source; the live
/// `ff_boot_report` store is only read once the gate is accepted.
final class RecoveryPresenter: ObservableObject {
    @Published private(set) var document: BootReportDocument?
    @Published private(set) var errorKey: I18nKey?
    @Published private(set) var didCopyDiagnostics = false

    let gate: P7aGate
    private let liveLoader: () throws -> BootReportDocument
    private let clipboard: RecoveryClipboard

    /// Every catalog key rendered by the recovery screen.
    static let localizationKeys: [I18nKey] = [
        "recovery.title",
        "recovery.outcome.normal",
        "recovery.outcome.safe_mode",
        "recovery.outcome.recovery",
        "recovery.reason.label",
        "recovery.read_only",
        "recovery.details",
        "recovery.copy_diagnostics",
        "recovery.detail.failed",
        "recovery.detail.warning",
        "recovery.detail.skipped",
        "recovery.detail.pending",
        "recovery.detail.generation",
        "recovery.detail.current",
        "recovery.detail.last_good",
    ] + reasonKeyMap.values.sorted()

    /// Known report reason tokens mapped to catalog keys. Unknown tokens are
    /// shown as the store's data token (never re-derived locally).
    private static let reasonKeyMap: [String: I18nKey] = {
        var map: [String: I18nKey] = [:]
        for token in [
            "ok", "explicit", "crash_loop", "corrupt_boot_marker",
            "corrupt_config", "config_invalid", "lock_missing",
            "artifact_unavailable", "no_usable_generation", "corrupt_journal",
            "corrupt_quarantine", "quarantine_conflict", "version_too_new",
            "rollback", "quarantined", "retry", "trial_retried", "trial_expired",
            "fell_back_to_last_good", "broken_generation", "last_good_demoted",
            "pointer_reconciled", "quarantine_applied", "staging_cleaned",
            "uncommitted_current", "safe_mode_reconfigured", "artifact_fallback",
            "journal_completed", "litter_cleaned",
        ] {
            map[token] = "recovery.reason.\(token)"
        }
        return map
    }()

    init(
        gate: P7aGate = .current,
        liveLoader: @escaping () throws -> BootReportDocument = {
            throw FastFormError(
                operation: "ff_store_open",
                status: FfCode.invalidArgument
            )
        },
        document: BootReportDocument? = nil,
        clipboard: RecoveryClipboard = SystemRecoveryClipboard()
    ) {
        self.gate = gate
        self.liveLoader = liveLoader
        self.clipboard = clipboard
        if let document {
            self.document = document
            self.errorKey = nil
        } else {
            reload()
        }
    }

    /// Loads from the live store only after the M3 gate; before it, always
    /// the pinned fixture (never the live store).
    func reload() {
        do {
            let loaded: BootReportDocument
            if gate.acceptsLiveStore {
                loaded = try liveLoader()
            } else {
                loaded = try BootReport.pinnedFixtureDocument()
            }
            document = loaded
            errorKey = nil
            didCopyDiagnostics = false
        } catch {
            document = nil
            errorKey = "error.internal"
            didCopyDiagnostics = false
        }
    }

    // MARK: - Report data

    var report: BootReport? { document?.report }

    var outcome: BootReportOutcome? { report?.outcome }

    var reason: String? { report?.reason }

    /// D5(a): store `actions[]` never become UI controls.
    var actionControls: [String] { [] }

    static func outcomeKey(for outcome: BootReportOutcome) -> I18nKey {
        switch outcome {
        case .normal: "recovery.outcome.normal"
        case .safeMode: "recovery.outcome.safe_mode"
        case .recovery: "recovery.outcome.recovery"
        }
    }

    static func reasonKey(for reason: String) -> I18nKey? {
        reasonKeyMap[reason]
    }

    func localizedOutcome(locale: UiLocale) -> String {
        guard let outcome = report?.outcome else { return "" }
        return Strings.text(Self.outcomeKey(for: outcome), locale: locale)
    }

    func localizedReason(locale: UiLocale) -> String {
        guard let reason = report?.reason else { return "" }
        if let key = Self.reasonKey(for: reason) {
            return Strings.text(key, locale: locale)
        }
        return reason
    }

    /// Store-reported details rendered as localized rows. Nothing here
    /// decides the outcome or reason; it only formats the report fields.
    func detailRows(locale: UiLocale) -> [RecoveryDetailRow] {
        guard let report else { return [] }
        var rows: [RecoveryDetailRow] = []
        let failedLabel = Strings.text("recovery.detail.failed", locale: locale)
        for (index, failure) in report.failed.enumerated() {
            var parts = [failure.code]
            if !failure.detail.isEmpty {
                parts.append(failure.detail)
            }
            var text = "\(failedLabel): \(failure.id)"
            if !failure.version.isEmpty {
                text += " \(failure.version)"
            }
            text += " — \(parts.joined(separator: ": "))"
            if failure.attempts > 0 {
                text += " (\(failure.attempts))"
            }
            rows.append(RecoveryDetailRow(id: "failed.\(index)", text: text))
        }
        let warningLabel = Strings.text("recovery.detail.warning", locale: locale)
        for (index, warning) in report.warnings.enumerated() {
            rows.append(RecoveryDetailRow(
                id: "warning.\(index)",
                text: "\(warningLabel): \(warning.code) — \(warning.detail)"
            ))
        }
        let skippedLabel = Strings.text("recovery.detail.skipped", locale: locale)
        for (index, skipped) in report.skipped.enumerated() {
            rows.append(RecoveryDetailRow(
                id: "skipped.\(index)",
                text: "\(skippedLabel): \(skipped.id) \(skipped.version) — \(skipped.reason)"
            ))
        }
        let pendingLabel = Strings.text("recovery.detail.pending", locale: locale)
        for (index, pending) in report.pending.enumerated() {
            rows.append(RecoveryDetailRow(
                id: "pending.\(index)",
                text: "\(pendingLabel): \(pending.id) — \(pending.awaitingCapability)"
            ))
        }
        if let generation = report.generation {
            let label = Strings.text("recovery.detail.generation", locale: locale)
            rows.append(RecoveryDetailRow(id: "generation", text: "\(label): \(generation)"))
        }
        if let current = report.current {
            let label = Strings.text("recovery.detail.current", locale: locale)
            rows.append(RecoveryDetailRow(id: "current", text: "\(label): \(current)"))
        }
        if let lastGood = report.lastGood {
            let label = Strings.text("recovery.detail.last_good", locale: locale)
            rows.append(RecoveryDetailRow(id: "last_good", text: "\(label): \(lastGood)"))
        }
        return rows
    }

    /// Pure screen model; D5(a) controls are only Details and Copy
    /// diagnostics, never Retry/Rollback/Disable.
    func content(locale: UiLocale) -> RecoveryScreenContent {
        RecoveryScreenContent(
            titleKey: "recovery.title",
            outcomeToken: report?.outcome.rawValue ?? "",
            outcomeText: localizedOutcome(locale: locale),
            reasonLabelKey: "recovery.reason.label",
            reasonToken: report?.reason ?? "",
            reasonText: localizedReason(locale: locale),
            readOnlyKey: "recovery.read_only",
            detailsLabelKey: "recovery.details",
            copyDiagnosticsLabelKey: "recovery.copy_diagnostics",
            detailRows: detailRows(locale: locale),
            controlKeys: ["recovery.details", "recovery.copy_diagnostics"],
            actionKeys: []
        )
    }

    /// Copies the exact store-rendered JSON bytes validated at decode time;
    /// never raw paths or secrets.
    func copyDiagnostics() {
        guard let rawJSON = document?.rawJSON else { return }
        clipboard.copy(rawJSON)
        didCopyDiagnostics = true
    }
}
