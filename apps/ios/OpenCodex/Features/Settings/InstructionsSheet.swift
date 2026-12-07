import SwiftUI

nonisolated struct Instructions: Codable, Sendable {
  var text: String
}

extension GatewayClient {
  /// A project's own instructions, sent with every chat in it (the desktop's Settings →
  /// Projects → Instructions; the gateway's `project-instructions.ts`).
  func projectInstructions(_ projectID: String) async throws -> Instructions {
    try await get("/projects/\(projectID)/instructions")
  }
  func saveProjectInstructions(_ projectID: String, _ text: String) async throws -> Instructions {
    try await send(
      request(
        url("/projects/\(projectID)/instructions"), method: "PUT",
        body: JSONEncoder().encode(Instructions(text: text))))
  }
  /// Instructions for every chat: OpenCode's global AGENTS.md (the gateway's
  /// `global-instructions.ts`).
  func globalInstructions() async throws -> Instructions {
    try await get("/instructions")
  }
  func saveGlobalInstructions(_ text: String) async throws -> Instructions {
    try await send(
      request(
        url("/instructions"), method: "PUT", body: JSONEncoder().encode(Instructions(text: text))))
  }
}

/// Edits a project's instructions, from its header's long-press menu. Port of the desktop's
/// `project-instructions.tsx`.
struct ProjectInstructionsSheet: View {
  let client: GatewayClient
  let projectID: String
  let name: String

  var body: some View {
    InstructionsSheet(
      title: "\(name) instructions",
      description:
        "Sent with every chat in this project. They're saved on your computer, not in the repo; for instructions your team shares, use the repo's AGENTS.md.",
      label: "Project instructions",
      identifier: "project-instructions",
      load: { [client, projectID] in try await client.projectInstructions(projectID).text },
      save: { [client, projectID] text in _ = try await client.saveProjectInstructions(projectID, text) })
  }
}

/// Edits instructions the gateway keeps: a project's own or the ones for every chat. Port of
/// the desktop's `instructions-dialog.tsx`.
struct InstructionsSheet: View {
  let title: String
  let description: String
  let label: String
  /// The accessibility identifier prefix.
  let identifier: String
  let load: @Sendable () async throws -> String
  let save: @Sendable (String) async throws -> Void
  /// `INSTRUCTIONS_MAX`.
  static let limit = 50_000

  @Environment(\.dismiss) private var dismiss
  @Environment(\.palette) private var palette
  @State private var text = ""
  @State private var loaded = false
  @State private var saving = false
  @State private var error: String?
  @FocusState private var focused: Bool

  var body: some View {
    NavigationStack {
      ScrollView {
        VStack(alignment: .leading, spacing: 12) {
          Text(description)
          .font(.footnote)
          .foregroundStyle(palette.color("text-secondary"))

          ZStack(alignment: .topLeading) {
            TextEditor(text: $text)
              .focused($focused)
              .font(.body)
              .foregroundStyle(palette.color("text"))
              .scrollContentBackground(.hidden)
              .padding(.horizontal, 10)
              .padding(.vertical, 8)
              .frame(minHeight: 280)
              .disabled(!loaded || saving)
              .accessibilityLabel(label)
              .accessibilityIdentifier("\(identifier).text")
              .onChange(of: text) { _, value in
                if value.count > Self.limit { text = String(value.prefix(Self.limit)) }
              }
            if text.isEmpty {
              Text(loaded ? "For example: Use pnpm, not npm. Run pnpm test before saying a change works." : "Loading…")
                .font(.body)
                .foregroundStyle(palette.color("text-tertiary"))
                .padding(.horizontal, 15)
                .padding(.vertical, 16)
                .allowsHitTesting(false)
            }
          }
          .background(palette.color("secondary"), in: .rect(cornerRadius: 16, style: .continuous))

          Text(
            text.count > Self.limit * 9 / 10
              ? "\(text.count.formatted()) of \(Self.limit.formatted()) characters."
              : "Open chats use the new instructions from their next message."
          )
          .font(.caption)
          .foregroundStyle(palette.color("text-tertiary"))

          if let error {
            HStack(spacing: 12) {
              Text(error)
                .font(.footnote)
                .foregroundStyle(palette.color("error"))
              if !loaded {
                Button("Retry") { Task { await reload() } }
                  .font(.footnote.weight(.semibold))
              }
            }
          }
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .padding(.bottom, 24)
      }
      .scrollDismissesKeyboard(.interactively)
      .background(palette.color("surface"))
      .navigationTitle(title)
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Cancel", systemImage: "xmark", role: .cancel) { dismiss() }
            .disabled(saving)
        }
        ToolbarItem(placement: .confirmationAction) {
          Button("Save", systemImage: "checkmark") { Task { await write() } }
            .disabled(!loaded || saving)
            .accessibilityIdentifier("\(identifier).save")
        }
      }
      .task { await reload() }
    }
    .interactiveDismissDisabled(saving)
  }

  private func reload() async {
    do {
      text = try await load()
      loaded = true
      error = nil
      if text.isEmpty { focused = true }
    } catch {
      self.error = error.localizedDescription
    }
  }

  private func write() async {
    saving = true
    defer { saving = false }
    do {
      try await save(text)
      dismiss()
    } catch {
      self.error = error.localizedDescription
    }
  }
}
