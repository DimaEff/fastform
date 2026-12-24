import Combine
import SwiftUI
import UIKit

/// Root composition of the app's screens (`plan/59` Task 10, Task 18).
///
/// The canvas is the primary screen; the library overlay/sheet is composed
/// here in the App layer so sibling Screens never reference each other
/// (`design/48 §6.2`). This view also forwards scene lifecycle to the crash
/// coordinator and acceptance harness (`design/50 §11.2`, `§12.2`).
struct RootView: View {
    let environment: AppEnvironment
    @StateObject private var settings = SettingsPresenter()
    @Environment(\.scenePhase) private var scenePhase
    @State private var lastScenePhase: ScenePhase?

    init(environment: AppEnvironment = AppEnvironment()) {
        self.environment = environment
    }

    private var preferredColorScheme: ColorScheme? {
        switch settings.appearance {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }

    var body: some View {
        CanvasScreen(
            locale: settings.language,
            settings: settings,
            acceptance: environment.acceptance,
            onDocumentSessionOpened: { [environment] saveHook in
                environment.documentSessionOpened(saveHook: saveHook)
            },
            onDocumentSessionClosed: { [environment] in
                environment.documentSessionClosed()
            }
        ) { onOpen, onClose in
            AnyView(
                LibraryScreen(
                    locale: settings.language,
                    onOpen: onOpen,
                    onClose: onClose
                )
            )
        }
        .preferredColorScheme(preferredColorScheme)
        .onAppear {
            environment.start()
            if lastScenePhase == nil {
                forwardScenePhase(scenePhase)
            }
        }
        .onChange(of: scenePhase) { _, phase in
            forwardScenePhase(phase)
        }
        .onReceive(
            NotificationCenter.default.publisher(
                for: UIApplication.willTerminateNotification
            )
        ) { _ in
            environment.willTerminate()
        }
    }

    private func forwardScenePhase(_ phase: ScenePhase) {
        let previous = lastScenePhase
        lastScenePhase = phase
        switch phase {
        case .active:
            if previous == .background {
                environment.sceneWillEnterForeground()
            }
            if previous != .active {
                environment.sceneDidBecomeActive()
            }
        case .inactive:
            if previous == .background {
                environment.sceneWillEnterForeground()
            }
        case .background:
            environment.sceneDidEnterBackground()
        @unknown default:
            break
        }
    }
}
