import XCTest

/// Task 9 creates the UI-test target and the scheme `testTargets` entry;
/// Task 21 fills the target with the end-to-end XCUITest scenario.
final class FastFormDemoUITests: XCTestCase {
    func testUITestTargetIsConfigured() {
        let bundle = Bundle(for: Self.self)
        XCTAssertFalse(bundle.bundleIdentifier?.isEmpty ?? true)
    }
}
