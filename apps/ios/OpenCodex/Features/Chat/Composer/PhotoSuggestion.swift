import Photos
import SwiftUI
import UniformTypeIdentifiers

struct PhotoSuggestion: View {
  let available: Bool
  let onPaste: ([NSItemProvider]) -> Void
  let onPhoto: (Data) -> Void

  @Environment(\.scenePhase) private var phase
  @Environment(\.palette) private var palette
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @AppStorage("composer.lastPhotoChange") private var lastChange = -1
  @AppStorage("composer.lastScreenshotTime") private var lastScreenshot = 0.0
  @State private var offered: Offer?
  @State private var canReadPhotos = false

  private enum Offer {
    case screenshot(PHAsset, UIImage)
    case clipboard(Int, Date)

    var expires: Date {
      switch self {
      case .screenshot(let asset, _): (asset.creationDate ?? .distantPast).addingTimeInterval(90)
      case .clipboard(_, let date): date.addingTimeInterval(90)
      }
    }
  }

  var body: some View {
    VStack(spacing: 0) {
      if let offered {
        HStack(spacing: 0) {
          switch offered {
          case .screenshot(let asset, let thumbnail):
            Button {
              dismiss()
              onPaste([asset.screenshotProvider])
            } label: {
              HStack(spacing: 10) {
                Image(uiImage: thumbnail)
                  .resizable().scaledToFill()
                  .frame(width: 36, height: 36)
                  .clipShape(.rect(cornerRadius: 10))
                  .accessibilityHidden(true)
                Text("Send photo?")
              }
              .padding(.leading, 9)
              .padding(.trailing, 2)
              .frame(height: 50)
              .contentShape(.rect)
            }
            .accessibilityHint("Attaches the screenshot to your draft.")
            .accessibilityIdentifier("composer.pastePhoto")
          case .clipboard(let revision, _):
            ClipboardSuggestion(
              onPaste: { providers in
                dismiss()
                onPaste(providers)
              },
              onPhoto: { data in
                dismiss()
                onPhoto(data)
              })
            .id(revision)
          }
          Button(action: dismiss) {
            Image(systemName: "xmark")
              .font(.system(size: 14, weight: .medium))
              .foregroundStyle(palette.color("text-secondary"))
              .frame(width: 44, height: 50)
              .contentShape(.rect)
          }
          .accessibilityLabel("Dismiss photo suggestion")
          .accessibilityIdentifier("composer.dismissPhoto")
        }
        .font(.body)
        .foregroundStyle(palette.color("text"))
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .allowsHitTesting(available)
        .glassEffect(.regular.interactive(), in: .capsule)
        .padding(.bottom, 9)
        .transition(reduceMotion ? .opacity : .opacity.combined(with: .scale(scale: 0.94, anchor: .bottom)))
      }
    }
    .onChange(of: available) { _, available in
      if !available { dismiss() }
    }
    .onChange(of: phase, initial: true) { _, phase in
      guard phase == .active else { return }
      canReadPhotos = PHPhotoLibrary.authorizationStatus(for: .readWrite) == .authorized
      if !canReadPhotos {
        if case .screenshot = offered { dismiss() }
        suggest(nil)
      }
    }
    .onReceive(NotificationCenter.default.publisher(for: UIApplication.userDidTakeScreenshotNotification)) { _ in
      guard available, PHPhotoLibrary.authorizationStatus(for: .readWrite) == .notDetermined else { return }
      Task {
        canReadPhotos = await PHPhotoLibrary.requestAuthorization(for: .readWrite) == .authorized
      }
    }
    .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
      if phase == .active { suggest(nil) }
    }
    .task(id: phase == .active && available && canReadPhotos) {
      guard phase == .active, available, canReadPhotos else { return }
      // A screenshot can finish saving after the notification or after returning to the app.
      let changes = PhotoChanges()
      PHPhotoLibrary.shared().register(changes)
      defer { PHPhotoLibrary.shared().unregisterChangeObserver(changes) }
      changes.events.continuation.yield()
      for await _ in changes.events.stream {
        let recent = await PHAsset.recentScreenshot(after: lastScreenshot)
        guard !Task.isCancelled else { return }
        suggest(recent)
      }
    }
    .task(id: offered?.expires) {
      guard let deadline = offered?.expires else { return }
      try? await Task.sleep(for: .seconds(max(0, deadline.timeIntervalSinceNow)))
      if !Task.isCancelled { dismiss() }
    }
  }

  /// Save only a timestamp and a pasteboard revision. If both arrive together, prefer the screenshot.
  private func suggest(_ screenshot: (PHAsset, UIImage)?) {
    let board = UIPasteboard.general
    let change = board.changeCount
    let newCopy = change != lastChange && board.hasImages
    if newCopy { lastChange = change }
    if let (asset, thumbnail) = screenshot, let date = asset.creationDate,
      date.timeIntervalSince1970 > lastScreenshot {
      lastScreenshot = date.timeIntervalSince1970
      if available { show(.screenshot(asset, thumbnail)) }
    } else if newCopy, available {
      show(.clipboard(change, Date()))
    } else if case .clipboard(let old, _) = offered, old != change {
      dismiss()
    }
  }

  private func show(_ offer: Offer?) {
    withAnimation(.easeOut(duration: reduceMotion ? 0.12 : 0.2)) { offered = offer }
  }

  private func dismiss() {
    if case .clipboard = offered { lastChange = UIPasteboard.general.changeCount }
    show(nil)
  }
}

private final class PhotoChanges: NSObject, PHPhotoLibraryChangeObserver {
  nonisolated let events = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))

  nonisolated func photoLibraryDidChange(_ changeInstance: PHChange) {
    events.continuation.yield()
  }
}

private extension PHAsset {
  @concurrent static func recentScreenshot(after timestamp: Double) async -> (PHAsset, UIImage)? {
    let options = PHFetchOptions()
    let since = max(Date().addingTimeInterval(-90), Date(timeIntervalSince1970: timestamp))
    options.predicate = NSPredicate(
      format: "creationDate > %@ AND creationDate <= %@ AND (mediaSubtypes & %d) != 0",
      since as NSDate, Date() as NSDate, PHAssetMediaSubtype.photoScreenshot.rawValue)
    options.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: false)]
    options.fetchLimit = 1
    guard let asset = PHAsset.fetchAssets(with: .image, options: options).firstObject else { return nil }
    let request = PHImageRequestOptions()
    request.deliveryMode = .highQualityFormat
    request.resizeMode = .exact
    return await withCheckedContinuation { continuation in
      PHImageManager.default().requestImage(
        for: asset, targetSize: CGSize(width: 108, height: 108), contentMode: .aspectFill, options: request
      ) { image, _ in
        continuation.resume(returning: image.map { (asset, $0) })
      }
    }
  }

  /// The original goes through the same size limits and encoding as a pasted photo, only on tap.
  var screenshotProvider: NSItemProvider {
    let provider = NSItemProvider()
    provider.registerDataRepresentation(for: contentType, visibility: .all) { completion in
      PHImageManager.default().requestImageDataAndOrientation(for: self, options: nil) { data, _, _, info in
        completion(data, info?[PHImageErrorKey] as? Error)
      }
      return nil
    }
    return provider
  }
}

/// Only the system icon can guarantee a prompt-free paste. If iOS refuses a tap on
/// the custom title, let UIKit own the entire action instead of retrying the read.
private struct ClipboardSuggestion: View {
  let onPaste: ([NSItemProvider]) -> Void
  let onPhoto: (Data) -> Void
  @State private var reading = false
  @State private var needsSystemPaste = false

  var body: some View {
    HStack(spacing: 0) {
      if needsSystemPaste {
        ClipboardPaste(iconOnly: false, onPaste: onPaste)
          .frame(width: 144, height: 44)
          .padding(.leading, 3)
      } else {
        ClipboardPaste(iconOnly: true, onPaste: onPaste)
          .frame(width: 40, height: 40)
          .padding(.leading, 6)
        Button { reading = true } label: {
          Text("Send photo?")
            .padding(.leading, 9)
            .padding(.trailing, 2)
            .frame(height: 50)
            .contentShape(.rect)
        }
      }
    }
    .allowsHitTesting(!reading)
    .task(id: reading) {
      guard reading else { return }
      let image = UIPasteboard.general.itemProviders.first {
        $0.hasItemConformingToTypeIdentifier(UTType.image.identifier)
      }
      let data = await image?.photoData()
      guard !Task.isCancelled else { return }
      reading = false
      if let data { onPhoto(data) } else { needsSystemPaste = true }
    }
  }
}

private struct ClipboardPaste: UIViewRepresentable {
  let iconOnly: Bool
  let onPaste: ([NSItemProvider]) -> Void

  final class Target: UIView {
    var onPaste: (([NSItemProvider]) -> Void)?
    override func paste(itemProviders: [NSItemProvider]) { onPaste?(itemProviders) }
  }

  func makeCoordinator() -> Target {
    let target = Target()
    target.pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.image.identifier])
    return target
  }

  func makeUIView(context: Context) -> UIPasteControl {
    let configuration = UIPasteControl.Configuration()
    configuration.displayMode = iconOnly ? .iconOnly : .iconAndLabel
    configuration.cornerStyle = .capsule
    configuration.baseBackgroundColor = .systemGray5
    configuration.baseForegroundColor = .label
    let control = UIPasteControl(configuration: configuration)
    control.target = context.coordinator
    control.accessibilityIdentifier = "composer.pastePhoto"
    control.accessibilityHint = "Attaches the copied photo to your draft."
    return control
  }

  func updateUIView(_ control: UIPasteControl, context: Context) {
    context.coordinator.onPaste = onPaste
  }
}
