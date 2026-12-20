import SwiftUI

/// Root composition of the app's screens (`plan/59` Task 10, Task 18).
///
/// The canvas is the primary screen; the library overlay/sheet is composed
/// here in the App layer so sibling Screens never reference each other
/// (`design/48 §6.2`).
struct RootView: View {
    let environment: AppEnvironment
    @StateObject private var settings = SettingsPresenter()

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
        CanvasScreen(locale: settings.language, settings: settings) { onOpen, onClose in
            AnyView(
                LibraryScreen(
                    locale: settings.language,
                    onOpen: onOpen,
                    onClose: onClose
                )
            )
        }
        .preferredColorScheme(preferredColorScheme)
    }
}
