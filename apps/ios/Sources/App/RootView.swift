import SwiftUI

/// Root composition of the app's screens (`plan/59` Task 10).
///
/// The M4 app has one screen; later tasks add the library, recovery, and
/// overlay composition below this view.
struct RootView: View {
    let environment: AppEnvironment

    init(environment: AppEnvironment = AppEnvironment()) {
        self.environment = environment
    }

    var body: some View {
        CanvasScreen(locale: environment.locale)
    }
}
