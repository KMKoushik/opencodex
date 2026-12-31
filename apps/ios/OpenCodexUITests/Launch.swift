import XCTest

/// Launches the app against a loopback gateway (the simulator shares the Mac's network).
/// Set `OPENCODEX_GATEWAY` in the test scheme's environment, or it defaults to the dev port.
extension XCUIApplication {
  static func opencodex(_ arguments: [String] = []) -> XCUIApplication {
    let app = XCUIApplication()
    let gateway = ProcessInfo.processInfo.environment["OPENCODEX_GATEWAY"] ?? "http://127.0.0.1:4310"
    // Only the notification tests start at first pairing. On a fresh simulator the
    // prompt can appear after the first screen and intercept its first tap.
    let asked = arguments.contains("-reset") ? "NO" : "YES"
    app.launchArguments = ["-gateway", gateway, "-notificationsAsked", asked] + arguments
    return app
  }
}
