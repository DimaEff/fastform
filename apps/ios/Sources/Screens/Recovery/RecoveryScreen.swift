import SwiftUI

/// Read-only recovery screen (`plan/59` Task 19, `design/48 §2.7`, §1.7,
/// D5(a)).
///
/// Renders the store's `outcome`, `reason` and details as localized strings
/// from the en/ru catalogs. Under D5(a) the only controls are `Details` and
/// `Copy diagnostics`; there are no Retry/Rollback/Disable buttons, not even
/// disabled ones. "Copy diagnostics" copies the store-rendered JSON.
struct RecoveryScreen: View {
    @ObservedObject var presenter: RecoveryPresenter
    let locale: UiLocale
    @State private var showsDetails = false

    init(presenter: RecoveryPresenter, locale: UiLocale = .en) {
        self.presenter = presenter
        self.locale = locale
    }

    var body: some View {
        let content = presenter.content(locale: locale)
        SlotView(
            slot: .dialogsRecovery,
            environment: SlotEnvironment(locale: locale)
        ) {
            ZStack {
                UiTokens.Color.canvas.opacity(0.35)
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
                VStack(alignment: .leading, spacing: UiTokens.Space.s3) {
                    Text(Strings.text(content.titleKey, locale: locale))
                        .font(UiTokens.Typography.title)
                        .accessibilityIdentifier("recovery.title")

                    Text(content.outcomeText)
                        .font(UiTokens.Typography.body)
                        .accessibilityIdentifier("recovery.outcome")

                    VStack(alignment: .leading, spacing: UiTokens.Space.s1) {
                        Text(Strings.text(content.reasonLabelKey, locale: locale))
                            .font(UiTokens.Typography.caption)
                            .foregroundStyle(.secondary)
                        Text(content.reasonText)
                            .font(UiTokens.Typography.body)
                            .accessibilityIdentifier("recovery.reason")
                    }

                    Text(Strings.text(content.readOnlyKey, locale: locale))
                        .font(UiTokens.Typography.caption)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("recovery.read_only")

                    if showsDetails {
                        VStack(alignment: .leading, spacing: UiTokens.Space.s1) {
                            ForEach(content.detailRows, id: \.id) { row in
                                Text(row.text)
                                    .font(UiTokens.Typography.caption)
                                    .accessibilityIdentifier("recovery.detail.\(row.id)")
                            }
                        }
                        .accessibilityIdentifier("recovery.details")
                    }

                    HStack(spacing: UiTokens.Space.s2) {
                        Button(Strings.text(content.detailsLabelKey, locale: locale)) {
                            showsDetails.toggle()
                        }
                        .accessibilityIdentifier("recovery.details.button")

                        Button(Strings.text(content.copyDiagnosticsLabelKey, locale: locale)) {
                            presenter.copyDiagnostics()
                        }
                        .accessibilityIdentifier("recovery.copy_diagnostics.button")
                    }
                    .buttonStyle(.bordered)
                }
                .padding(UiTokens.Space.s5)
                .frame(maxWidth: 360, alignment: .leading)
                .background(
                    UiTokens.Color.surface,
                    in: RoundedRectangle(cornerRadius: UiTokens.Radius.l)
                )
            }
        }
    }
}
