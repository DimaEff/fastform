import SwiftUI

/// Root composition of the app's screens (`plan/59` Task 10, Task 18).
///
/// The canvas is the primary screen; the library overlay/sheet is composed
/// here in the App layer so sibling Screens never reference each other
/// (`design/48 §6.2`).
struct RootView: View {
    let environment: AppEnvironment

    init(environment: AppEnvironment = AppEnvironment()) {
        self.environment = environment
    }

    var body: some View {
        CanvasScreen(locale: environment.locale) { onOpen, onClose in
            AnyView(
                LibraryScreen(
                    locale: environment.locale,
                    onOpen: onOpen,
                    onClose: onClose
                )
            )
        }
    }
}
