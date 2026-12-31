import XCTest

/// The whole loop through the real UI: threads → new chat → send → approve the edit → reply.
/// The test project asks before edits, so the file exists only if the approval went through.
nonisolated final class FlowTests: XCTestCase {
  override func setUp() {
    continueAfterFailure = false
  }

  @MainActor func testNewChatApprovesAnEditAndReplies() throws {
    let name = "flow-\(UUID().uuidString.prefix(8).lowercased()).md"
    let file = URL(fileURLWithPath: TestGateway.project).appending(path: name)
    let app = XCUIApplication.opencodex()
    app.launch()

    XCTAssertTrue(app.buttons["new-chat"].waitForExistence(timeout: 20))
    app.buttons["new-chat"].tap()
    let project = app.buttons["project-proj"]
    XCTAssertTrue(project.waitForExistence(timeout: 10))
    project.tap()
    XCTAssertTrue(app.descendants(matching: .any)["chat.new"].waitForExistence(timeout: 10))

    let input =
      app.textViews["composer.input"].exists
      ? app.textViews["composer.input"] : app.textFields["composer.input"]
    input.tap()
    // The test server's scripted model writes the file with its write tool.
    input.typeText("write \(name): hello from the phone")
    app.buttons["composer.send"].tap()

    let card = app.descendants(matching: .any)["request.permission"]
    XCTAssertTrue(card.waitForExistence(timeout: 90), "The edit should ask for approval")
    app.buttons["permission.once"].tap()
    XCTAssertTrue(card.waitForNonExistence(timeout: 20))

    let written = NSPredicate { _, _ in FileManager.default.fileExists(atPath: file.path) }
    wait(for: [expectation(for: written, evaluatedWith: nil)], timeout: 90)
    XCTAssertEqual(
      try String(contentsOf: file, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
      "hello from the phone")

    // The agent may ask again (e.g. to `cat` the file); approve until the reply finishes,
    // when Send replaces Stop and the turn header settles.
    let deadline = Date.now.addingTimeInterval(120)
    // Send stays beside Stop, as on the desktop, so wait for Stop to go away.
    while app.buttons["composer.stop"].exists, Date.now < deadline {
      if card.exists, app.buttons["permission.once"].isHittable { app.buttons["permission.once"].tap() }
      _ = app.buttons["composer.stop"].waitForNonExistence(timeout: 2)
    }
    XCTAssertFalse(app.buttons["composer.stop"].exists, "The reply should finish")
    XCTAssertTrue(
      app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Worked for'")).firstMatch
        .waitForExistence(timeout: 90))

    // The chat's "…" opens the thread sheet with the desktop's thread actions.
    app.buttons["chat.actions"].tap()
    XCTAssertTrue(app.descendants(matching: .any)["sheet.title"].waitForExistence(timeout: 5))
    let rename = app.buttons["Rename thread"]
    for _ in 0..<6 where !rename.exists { app.collectionViews.firstMatch.swipeUp() }
    XCTAssertTrue(rename.waitForExistence(timeout: 5))
    try? FileManager.default.removeItem(at: file)
  }

  /// Choosing New worktree under a new chat's composer moves the chat before its first prompt.
  @MainActor func testNewChatStartsInAWorktree() async throws {
    let root = "/private/var/folders/vc/0tczn37n3wn7qz1g3g1933_40000gn/T/opencode/ocios/long-transcript"
    let title = "Worktree \(UUID().uuidString.prefix(6))"
    let app = XCUIApplication.opencodex()
    app.launch()
    XCTAssertTrue(app.buttons["new-chat"].waitForExistence(timeout: 20))
    app.buttons["new-chat"].tap()
    let project = app.buttons["project-long-transcript"]
    XCTAssertTrue(project.waitForExistence(timeout: 10))
    project.tap()

    let mode = app.buttons["newThread.workspace.mode"]
    XCTAssertTrue(mode.waitForExistence(timeout: 10))
    mode.tap()
    app.buttons["New worktree"].tap()
    let input =
      app.textViews["composer.input"].exists
      ? app.textViews["composer.input"] : app.textFields["composer.input"]
    input.tap()
    input.typeText("Reply with exactly: \(title)")
    app.buttons["composer.send"].tap()

    try await TestGateway().verifyWorktree(prompt: "Reply with exactly: \(title)", root: root)
  }
}

extension TestGateway {
  /// Other tests create threads concurrently and remote search only checks titles.
  /// Identify this run by its actual prompt, then check for a linked checkout's gitfile.
  func verifyWorktree(prompt: String, root: String) async throws {
    try await waitFor {
      let page = try await call("/session-search") as? [String: Any]
      for item in (page?["sessions"] as? [[String: Any]] ?? []).prefix(20) {
        guard let id = item["id"] as? String, let dir = item["directory"] as? String, dir != root,
          let git = try? String(contentsOfFile: dir + "/.git", encoding: .utf8),
          git.hasPrefix("gitdir: "), try await userTexts(id).contains(prompt)
        else { continue }
        return true
      }
      return false
    }
  }
}
