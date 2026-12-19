import SwiftUI

@main
struct FastFormApp: App {
    private let environment = AppEnvironment()

    var body: some Scene {
        WindowGroup {
            RootView(environment: environment)
        }
    }
}
