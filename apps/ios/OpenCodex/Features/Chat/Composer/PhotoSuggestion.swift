import SwiftUI
import UIKit

/// Only inspect metadata until the user explicitly asks to paste. UIKit doesn't expose a
/// copy timestamp, so age the suggestion from the first time we see a new clipboard revision.
struct PhotoSuggestion: View {
  let available: Bool
  let onPaste: ([NSItemProvider]) -> Void

  @Environment(\.scenePhase) private var phase
  @Environment(\.palette) private var palette
  @AppStorage("composer.lastPhotoChange") private var lastChange = -1
  @State private var offered: Int?

  var body: some View {
    Group {
      if let offered, available, offered == lastChange {
        HStack(spacing: 0) {
          Label("Send photo?", systemImage: "photo")
            .font(.subheadline.weight(.medium))
            .foregroundStyle(palette.color("text"))
            .padding(.leading, 16)
            .padding(.trailing, 12)
          // A regular button reading itemProviders can trigger a consent dialog or be denied.
          // PasteButton is the system-authorized gesture, including for another app's images.
          PasteButton(supportedContentTypes: [.image]) { providers in
            self.offered = nil
            onPaste(providers)
          }
          .labelStyle(.titleOnly)
          .controlSize(.small)
          .buttonBorderShape(.capsule)
          .tint(palette.color(palette.dark ? "on-primary" : "primary"))
          .accessibilityHint("Attaches the copied photo to your draft.")
          .accessibilityIdentifier("composer.pastePhoto")
          Button {
            self.offered = nil
          } label: {
            Image(systemName: "xmark")
              .font(.caption.weight(.semibold))
              .foregroundStyle(palette.color("text-secondary"))
              .frame(width: 44, height: 44)
              .contentShape(.rect)
          }
          .accessibilityLabel("Dismiss photo suggestion")
          .accessibilityIdentifier("composer.dismissPhoto")
        }
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .glassEffect(.regular, in: .capsule)
        .frame(maxWidth: .infinity, alignment: .leading)
        .transition(.opacity)
      }
    }
    .onChange(of: phase, initial: true) { _, _ in refresh() }
    .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
      refresh()
    }
    .onChange(of: available) { _, available in
      if !available { offered = nil }
    }
    .task(id: offered) {
      guard offered != nil else { return }
      try? await Task.sleep(for: .seconds(90))
      if !Task.isCancelled { offered = nil }
    }
  }

  private func refresh() {
    guard phase == .active else { return }
    let board = UIPasteboard.general
    let change = board.changeCount
    guard change != lastChange else { return }
    offered = nil
    guard board.hasImages else { return }
    lastChange = change
    if available { offered = change }
  }
}
