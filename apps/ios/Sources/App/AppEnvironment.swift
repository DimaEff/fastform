/// Process-wide services and environment shared by the app shell
/// (`plan/59` Task 10).
struct AppEnvironment {
    /// UI language selected at launch; Settings persists the choice in Task 19.
    var locale: UiLocale = .en
}
