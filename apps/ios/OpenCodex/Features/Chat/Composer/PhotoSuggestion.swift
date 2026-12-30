import Photos
import SwiftUI
import UniformTypeIdentifiers

/// Like WhatsApp, offers only a screenshot just taken, once per screenshot. Copied images are
/// left to long-press Paste: Universal Clipboard moves the pasteboard on every Mac copy, so a
/// clipboard offer kept coming back.
struct PhotoSuggestion: View {
  let available: Bool
  let onPaste: ([NSItemProvider]) -> Void

  @Environment(\.scenePhase) private var phase
  @Environment(\.palette) private var palette
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @AppStorage("composer.lastScreenshotTime") private var lastScreenshot = 0.0
  @State private var offered: Offer?
  @State private var canReadPhotos = false

  private struct Offer {
    let asset: PHAsset
    let thumbnail: UIImage

    var expires: Date { (asset.creationDate ?? .distantPast).addingTimeInterval(90) }
  }

  var body: some View {
    VStack(spacing: 0) {
      if let offered {
        HStack(spacing: 0) {
          Button {
            dismiss()
            onPaste([offered.asset.screenshotProvider])
          } label: {
            HStack(spacing: 10) {
              Image(uiImage: offered.thumbnail)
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
      if !canReadPhotos { dismiss() }
    }
    .onReceive(NotificationCenter.default.publisher(for: UIApplication.userDidTakeScreenshotNotification)) { _ in
      guard available, PHPhotoLibrary.authorizationStatus(for: .readWrite) == .notDetermined else { return }
      Task {
        canReadPhotos = await PHPhotoLibrary.requestAuthorization(for: .readWrite) == .authorized
      }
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

  /// Each screenshot is offered once, in whichever chat sees it first; only its time is saved.
  private func suggest(_ screenshot: (PHAsset, UIImage)?) {
    guard let (asset, thumbnail) = screenshot, let date = asset.creationDate,
      date.timeIntervalSince1970 > lastScreenshot
    else { return }
    lastScreenshot = date.timeIntervalSince1970
    if available { show(Offer(asset: asset, thumbnail: thumbnail)) }
  }

  private func show(_ offer: Offer?) {
    withAnimation(.easeOut(duration: reduceMotion ? 0.12 : 0.2)) { offered = offer }
  }

  private func dismiss() {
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
