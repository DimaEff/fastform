import SwiftUI

@main
struct FastFormApp: App {
    private let environment: AppEnvironment

    init() {
        let environment = AppEnvironment()
        environment.start()
        self.environment = environment
    }

    var body: some Scene {
        WindowGroup {
            RootView(environment: environment)
        }
    }
}
