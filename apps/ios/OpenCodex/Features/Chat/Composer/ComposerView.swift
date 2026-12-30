import PhotosUI
import SwiftUI

/// The message composer, matching the desktop's `composer.tsx` at phone width: the input,
/// then the model controls on their own row (context ring, model chip, thinking), then
/// attach, Permissions, Stop and Send. A pending question takes the composer's place, as on
/// the desktop.
struct ComposerView: View {
  let model: ChatModel

  var body: some View {
    ComposerBody(model: model, draft: draft)
  }

  /// A new chat's draft follows it to the session its first send creates.
  private var draft: Draft {
    let store = DraftStore.shared
    let key = DraftStore.key(sessionID: model.sessionID, directory: model.directory)
    if model.sessionID != nil, model.directory != nil {
      store.move(from: DraftStore.key(sessionID: nil, directory: model.directory), to: key)
    }
    return store.draft(key)
  }
}

private struct ComposerBody: View {
  let model: ChatModel
  let draft: Draft

  @Environment(\.palette) private var palette
  @Environment(\.composerNavigation) private var navigation
  /// Settings → Appearance → Chat font size applies to the prompt too, like the desktop.
  @AppStorage(ChatFontSize.key) private var chatSize = ChatFontSize.standard

  @State private var sending = false
  @State private var stopping = false
  @State private var moving = false
  @State private var encoding = 0
  @State private var sendError: String?
  @State private var attachError: String?
  @State private var sent = 0
  @State private var picking = false
  /// An image is being dragged over the composer.
  @State private var dropTargeted = false
  /// The photo library or camera is open. The input is disabled meanwhile: as the "+" menu
  /// closes, UIKit hands the keyboard back to it, and the keyboard coming up over the photo
  /// picker (which runs in another process) makes the picker cancel itself on device.
  @State private var mediaOpen = false
  /// The "Add to Chat" sheet, and what was chosen in it (acted on once it has gone).
  @State private var attachSheet = false
  @State private var attachChoice: AttachSheet.Choice?
  @State private var importingFiles = false
  @State private var confirmFullAccess = false
  @State private var input = ComposerInput.Controller()
  @State private var selection: NSRange?
  @State private var dismissedMenu = false
  @State private var forkDraft: Draft.Snapshot?
  @State private var exported: ExportFile?
  @State private var mentions = MentionSearch()
  /// Room above the composer for the `/` and `@` menus.
  @State private var menuRoom: CGFloat = 280
  @State private var focused = false
  @State private var editMenuVisible = false

  private struct ExportFile: Identifiable {
    var url: URL
    var id: URL { url }
  }

  private var catalogs: ModelCatalogStore { .shared }
  private var entry: ModelCatalogStore.Entry? {
    model.projectDirectory.flatMap { catalogs.entries[$0] }
  }
  private var current: ModelRef? { model.currentModel(draft: draft, catalog: entry?.catalog) }
  private var currentInfo: ModelCatalog.Model? {
    guard let current else { return nil }
    return entry?.catalog?.data.first { $0.ref.key == current.key }
  }

  var body: some View {
    let forms = model.forms + model.activity.pendingForms
    VStack(spacing: 6) {
      ComposerStatus(pending: model.inbox.count, errors: notices)
      if let form = forms.first {
        QuestionDock(model: model, form: form, pendingCount: forms.count)
          .id(form.id)
          .transition(.opacity)
      } else {
        VStack(spacing: 0) {
          PhotoSuggestion(
            available: !editMenuVisible && !mediaOpen && !attachSheet && draft.text.isEmpty
              && draft.attachments.isEmpty && draft.quotes.isEmpty && encoding == 0 && !sending,
            onPaste: pasteImages)
          composer
        }
      }
    }
    .padding(.horizontal, 12)
    .padding(.bottom, 8)
    .animation(.snappy(duration: 0.2), value: model.running)
    .animation(.snappy(duration: 0.2), value: notices.map(\.id))
    .animation(.snappy(duration: 0.2), value: draft.attachments.count + encoding)
    .animation(.snappy(duration: 0.2), value: draft.quotes.count)
    .animation(.snappy(duration: 0.2), value: forms.first?.id)
    .sensoryFeedback(.impact(weight: .medium), trigger: sent)
    .task(id: model.projectDirectory) { await loadModels() }
    .sheet(isPresented: $picking) {
      ModelPicker(
        catalog: entry?.catalog,
        canonical: entry?.canonical ?? [:],
        loading: entry?.loading ?? true,
        error: entry?.error,
        current: current,
        // The chosen model's thinking levels, in the picker's bottom bar.
        variants: currentInfo?.variants?.map(\.id) ?? [],
        onSelect: { model.select($0, draft: draft, catalog: entry?.catalog) },
        onThinking: { variant in
          if let current {
            model.select(current.with(variant: variant), draft: draft, catalog: entry?.catalog)
          }
        },
        onRetry: { Task { await loadModels(force: true) } }
      )
      .presentationDetents([.medium, .large])
      .presentationDragIndicator(.visible)
    }
    .sheet(item: $exported) { file in
      ShareSheet(items: [file.url])
        .presentationDetents([.medium, .large])
    }
    .confirmationDialog(
      "Fork conversation", isPresented: forkPicking, titleVisibility: .visible
    ) {
      Button(sending ? "Forking…" : "Fork from latest") { fork(before: nil) }
      ForEach(model.visibleUserMessages(boundary: nil).reversed().prefix(20), id: \.id) { message in
        Button("Before: \(message.text.isEmpty ? "Attachments" : message.text)") {
          fork(before: message.id)
        }
      }
      Button("Cancel", role: .cancel) { forkDraft = nil }
    } message: {
      Text("Continue in a new thread from the latest state, or fork just before an earlier message.")
    }
    // On the composer itself, not the expanded row: "+" is also in the one-line layout.
    .sheet(isPresented: $attachSheet, onDismiss: attachChosen) {
      AttachSheet(
        cameraAvailable: MediaPicker.cameraAvailable,
        canAttach: draft.attachments.count < AttachmentEncoder.maxCount,
        fullAccess: fullAccess,
        fullAccessLocked: fullAccessLocked,
        onChoose: { choice in
          attachChoice = choice
          attachSheet = false
        },
        onFullAccessOff: { setFullAccess(false) })
    }
    .fileImporter(
      isPresented: $importingFiles, allowedContentTypes: [.image], allowsMultipleSelection: true
    ) { result in
      guard case .success(let urls) = result else { return }
      Task { await attach(files: urls) }
    }
    .alert("Enable full access?", isPresented: $confirmFullAccess) {
      Button("Cancel", role: .cancel) {}
      Button("Enable full access") { setFullAccess(true) }
    } message: {
      Text(PermissionControl.warning)
    }
    .onChange(of: draft.wantsFocus, initial: true) { _, wants in
      guard wants else { return }
      draft.wantsFocus = false
      focusAtEnd()
    }
    .onChange(of: mentionQuery?.query) { _, query in
      mentions.update(model.client, directory: model.projectDirectory, query: query)
    }
    .onChange(of: commandSearch) { _, searching in
      if searching, let directory = model.projectDirectory {
        Task { await SlashCatalogStore.shared.load(model.client, directory: directory) }
      }
    }
  }

  // MARK: Composer

  /// Like OpenCode's iPhone composer: a Liquid Glass capsule that's one line ("+ Message ↑")
  /// until you focus it or type; then the model row appears under the input.
  private var expanded: Bool {
    // Stays expanded while the picker is up, so closing it returns to the same layout.
    focused || picking || draft.hasContent || !draft.attachments.isEmpty || encoding > 0
  }

  private var composer: some View {
    VStack(alignment: .leading, spacing: 0) {
      if !draft.quotes.isEmpty {
        QuoteStrip(quotes: draft.quotes) { quote in
          draft.quotes.removeAll { $0.id == quote.id }
        }
        .padding(EdgeInsets(top: 4, leading: 6, bottom: 10, trailing: 6))
      }
      if !draft.attachments.isEmpty || encoding > 0 {
        AttachmentStrip(attachments: draft.attachments, encoding: encoding) { attachment in
          draft.attachments.removeAll { $0.id == attachment.id }
        }
        .padding(EdgeInsets(top: 4, leading: 6, bottom: 10, trailing: 6))
      }
      // The input keeps one position in both layouts, so it never loses focus as they swap.
      HStack(alignment: .center, spacing: 2) {
        if !expanded {
          plusMenu
        }
        let prompt = model.isSideChat ? "Ask a side question" : "Message"
        let font = Typography(UITraitCollection.current, chatSize: chatSize).body
        ComposerInput(
          draft: draft, controller: input, selection: $selection, focused: $focused,
          editMenuVisible: $editMenuVisible, prompt: prompt, font: font, onPaste: pasteImages
        )
        .overlay(alignment: .leading) {
          if draft.text.isEmpty {
            Text(prompt)
              .font(Font(font))
              .foregroundStyle(palette.color("text-tertiary"))
              .allowsHitTesting(false)
              .accessibilityHidden(true)
          }
        }
        .disabled(mediaOpen)
        .padding(.leading, expanded ? 8 : 0)
        .onChange(of: draft.text) { dismissedMenu = false }
        if !expanded {
          if model.running { stopButton }
          sendButton
        }
      }
      if expanded {
        footer
          // Compact chrome stops growing past xxxLarge; the controls offer the large content viewer.
          .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
          .transition(.opacity.combined(with: .move(edge: .bottom)))
      }
    }
    .padding(.horizontal, 8)
    .padding(.vertical, 4)
    .frame(minHeight: 52)
    .background {
      // Tapping the composer's empty space focuses the input.
      Color.clear
        .contentShape(.rect(cornerRadius: 26))
        .onTapGesture { focused = true }
    }
    .glassEffect(.regular.interactive(), in: .rect(cornerRadius: expanded ? 24 : 26))
    // Drop a screenshot (its thumbnail), a photo, or an image file to attach it.
    .overlay {
      if dropTargeted {
        RoundedRectangle(cornerRadius: expanded ? 24 : 26, style: .continuous)
          .strokeBorder(palette.color("accent"), lineWidth: 2)
          .allowsHitTesting(false)
      }
    }
    .onDrop(of: [.image], isTargeted: $dropTargeted) { providers in
      attachImages(providers)
    }
    .animation(.snappy(duration: 0.22), value: expanded)
    .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).minY } action: { top in
      // Below the navigation bar, at most the desktop's 320 px.
      menuRoom = min(320, max(132, top - 132))
    }
    .overlay(alignment: .top) {
      menu
        .alignmentGuide(.top) { $0[.bottom] + 8 }
    }
  }

  /// One row, like OpenCode's composer: attach and access in "+", the model and thinking level
  /// as one quiet menu, then Stop and Send. Context usage lives in Session details.
  private var footer: some View {
    HStack(spacing: 2) {
      plusMenu
        .padding(.leading, -10)

      modelMenu
        .layoutPriority(-1)

      Spacer(minLength: 4)

      if model.running {
        stopButton
      }
      sendButton
    }
  }

  /// "+": the "Add to Chat" sheet (`AttachSheet`). While typing, the keyboard goes down first.
  private var plusMenu: some View {
    Button(action: openAttachSheet) { plusLabel }
      .buttonStyle(.plain)
      .accessibilityShowsLargeContentViewer()
      .accessibilityLabel(plusAccessibilityLabel)
      .accessibilityIdentifier("composer.attach")
  }

  private var plusLabel: some View {
    Image(systemName: "plus")
      .font(.system(size: 18, weight: .regular))
      .foregroundStyle(palette.color("text-secondary"))
      .overlay(alignment: .topTrailing) {
        if fullAccess {
          // Full access is on: a small reminder, like the desktop's accent Permissions label.
          Image(systemName: "bolt.shield.fill")
            .font(.system(size: 10))
            .foregroundStyle(palette.color("warning"))
            .offset(x: 8, y: -6)
        }
      }
      .frame(width: 44, height: 44)
      .contentShape(.rect)
  }

  private var plusAccessibilityLabel: String {
    fullAccess ? "Attach and permissions, full access on" : "Attach and permissions"
  }

  private var fullAccessLocked: Bool { sending || (model.session == nil && model.sessionID != nil) }

  private func openAttachSheet() {
    guard focused else { return attachSheet = true }
    focused = false
    MediaPicker.afterKeyboardHides(timeout: 1.0) { attachSheet = true }
  }

  /// Runs the sheet's choice once it has fully gone, so a picker never opens over it.
  private func attachChosen() {
    guard let choice = attachChoice else { return }
    attachChoice = nil
    switch choice {
    case .camera: takePhoto()
    case .photos: pickFromLibrary()
    case .files: importingFiles = true
    case .fullAccessOn: confirmFullAccess = true
    }
  }

  /// Image files from the Files app, up to the attachment limit.
  private func attach(files urls: [URL]) async {
    let room = AttachmentEncoder.maxCount - draft.attachments.count
    var photos: [Data] = []
    for url in urls.prefix(max(0, room)) {
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      if let data = try? Data(contentsOf: url) { photos.append(data) }
    }
    await attach(photos)
  }

  private func pickFromLibrary() {
    openMedia {
      MediaPicker.pickPhotos(
        limit: AttachmentEncoder.maxCount - draft.attachments.count,
        onPick: { photos in Task { await attach(photos) } },
        onClose: mediaClosed)
    }
  }

  private func takePhoto() {
    openMedia {
      MediaPicker.takePhoto(onPick: { image in Task { await attach(image) } }, onClose: mediaClosed)
    }
  }

  private func mediaClosed() {
    mediaOpen = false
    MediaPicker.blocksTextFocus = false
  }

  /// "Claude Opus 5.5 · High": opens the model picker, whose bottom bar sets the thinking level.
  private var modelMenu: some View {
    let variants = currentInfo?.variants?.map(\.id) ?? []
    return Button {
      picking = true
    } label: {
      HStack(spacing: 5) {
        (Text(modelName)
          + Text(variants.isEmpty ? "" : " · \(thinkingLabel(current?.thinking))"))
          .lineLimit(1)
          .truncationMode(.middle)
        Image(systemName: "chevron.down")
          .font(.system(size: 11, weight: .medium))
      }
      .font(.subheadline)
      .foregroundStyle(palette.color("text-tertiary"))
      .frame(minHeight: 44)
      .contentShape(.rect)
    }
    .buttonStyle(.plain)
    .disabled(sending || entry?.catalog == nil)
    .accessibilityIdentifier("composer.model")
    .accessibilityLabel("Model")
    .accessibilityValue(
      variants.isEmpty ? modelName : "\(modelName), \(thinkingLabel(current?.thinking))")
  }

  private var fullAccess: Bool {
    model.sessionID == nil ? draft.fullAccess : (model.session?.fullAccess ?? false)
  }

  private func setFullAccess(_ on: Bool) {
    if model.sessionID == nil {
      draft.fullAccess = on
    } else {
      Task { await model.setFullAccess(on) }
    }
  }

  private var stopButton: some View {
    Button {
      Task { await stop() }
    } label: {
      Image(systemName: "stop.fill")
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(palette.color("text"))
        .frame(width: 22, height: 22)
    }
    .buttonStyle(.glass)
    .buttonBorderShape(.circle)
    .disabled(stopping)
    .accessibilityShowsLargeContentViewer()
    .accessibilityLabel("Stop")
    .accessibilityIdentifier("composer.stop")
  }

  @ViewBuilder private var sendButton: some View {
    let enabled = draft.hasContent && !sending && encoding == 0 && ready
    Button(action: send) {
      ZStack {
        if sending {
          ProgressView().controlSize(.small).tint(palette.color("on-primary"))
        } else {
          Image(systemName: "arrow.up")
            .font(.system(size: 15, weight: .semibold))
        }
      }
      .foregroundStyle(palette.color(enabled || sending ? "on-primary" : "text-tertiary"))
      .frame(width: 22, height: 22)
    }
    .buttonStyle(.glassProminent)
    .buttonBorderShape(.circle)
    .tint(palette.color(enabled || sending ? "primary" : "secondary"))
    .disabled(!enabled)
    .accessibilityShowsLargeContentViewer()
    .accessibilityLabel("Send message")
    .accessibilityHint(model.running ? "Steers the reply that’s running." : "")
    .accessibilityIdentifier("composer.send")
  }

  // MARK: Menus

  /// A bare `/query` while the input has focus.
  private var commandSearch: Bool {
    focused && !dismissedMenu && SlashCommand.isSearch(draft.text)
  }

  /// The caret as a UTF-16 offset, when nothing is selected.
  private var caret: Int {
    guard let selection else { return draft.text.utf16.count }
    return selection.length == 0 ? min(selection.location, draft.text.utf16.count) : -1
  }

  private var mentionQuery: (start: Int, query: String)? {
    guard focused, !dismissedMenu, !SlashCommand.isSearch(draft.text) else { return nil }
    let caret = self.caret
    guard caret >= 0 else { return nil }
    return Mentions.query(draft.text, caret: caret)
  }

  @ViewBuilder private var menu: some View {
    if commandSearch {
      let catalog = model.projectDirectory.flatMap { SlashCatalogStore.shared.entries[$0] }
      let available = (catalog?.commands ?? SlashCommand.local).filter { command in
        // A new thread can't run thread actions, and /new needs the host to navigate.
        guard SlashCommand.localNames.contains(command.name), command.skill == nil else { return true }
        if model.sessionID == nil { return false }
        if model.isSideChat && sideChatHiddenCommands.contains(command.name) { return false }
        return command.name != "new" || navigation.newThread != nil
      }
      let commands = SlashCommand.match(available, String(draft.text.dropFirst()))
      ComposerMenu(
        label: "Slash commands", maxHeight: menuRoom,
        items: commands.map { command in
          .init(id: command.name, title: "/\(command.name)", detail: command.description) {
            choose(command)
          }
        }
      ) {
        if catalog?.commands == nil, catalog?.error == nil {
          ComposerMenuNote(text: "Loading project commands…")
        }
        if catalog?.error != nil {
          ComposerMenuNote(text: "Could not load commands. Retry") {
            if let directory = model.projectDirectory {
              Task { await SlashCatalogStore.shared.load(model.client, directory: directory, force: true) }
            }
          }
        }
        if commands.isEmpty, catalog?.commands != nil || catalog?.error != nil {
          ComposerMenuNote(text: "No matching commands")
        }
      }
    } else if let query = mentionQuery {
      let options = mentions.options(query: query.query, sessionID: model.sessionID)
      ComposerMenu(
        label: "Mentions", maxHeight: menuRoom,
        items: options.map { option in
          .init(
            id: option.id,
            icon: option.kind.icon,
            title: option.label, detail: option.detail
          ) { choose(option, at: query.start) }
        }
      ) {
        if mentions.failed {
          ComposerMenuNote(text: "Some results could not load. Retry") {
            mentions.retry(model.client, directory: model.projectDirectory, query: query.query)
          }
        }
        if options.isEmpty, !mentions.failed {
          ComposerMenuNote(text: mentions.loading ? "Searching…" : "No matches")
        }
      }
    }
  }

  private func focusAtEnd() {
    focused = true
    selection = NSRange(location: draft.text.utf16.count, length: 0)
  }

  private func choose(_ command: SlashCommand) {
    draft.text = "/\(command.name) "
    dismissedMenu = true
    focusAtEnd()
  }

  private func choose(_ option: MentionOption, at start: Int) {
    let units = Array(draft.text.utf16)
    let caret = min(max(self.caret, start), units.count)
    let inserted = "\(option.mention.token) "
    var after = Array(units[caret...])
    if after.first == UInt16(UInt8(ascii: " ")) { after.removeFirst() }
    let before = String(decoding: units[..<start], as: UTF16.self)
    let text = before + inserted + String(decoding: after, as: UTF16.self)
    draft.mention(text, option.mention)
    let offset = (before + inserted).utf16.count
    selection = NSRange(location: offset, length: 0)
  }

  // MARK: Derived

  private var ready: Bool { model.sessionID == nil || model.session != nil }

  private var modelName: String {
    if let currentInfo { return currentInfo.name }
    if let current { return current.id }
    if entry?.error != nil { return "Models unavailable" }
    if entry?.catalog == nil { return "Loading models…" }
    return entry?.catalog?.data.isEmpty == false ? "Choose model" : "No models available"
  }

  private var forkPicking: Binding<Bool> {
    Binding { forkDraft != nil } set: { if !$0 { forkDraft = nil } }
  }

  private var notices: [ComposerStatus.Notice] {
    var notices: [ComposerStatus.Notice] = []
    if let sendError {
      notices.append(.init(id: "send", text: sendError) { self.sendError = nil })
    }
    if let attachError {
      notices.append(.init(id: "attach", text: attachError) { self.attachError = nil })
    }
    if let error = model.error {
      notices.append(.init(id: "model", text: error) { model.error = nil })
    }
    return notices
  }

  // MARK: Actions

  private func loadModels(force: Bool = false) async {
    guard let directory = model.projectDirectory else { return }
    await catalogs.load(model.client, directory: directory, force: force)
  }

  private func send() {
    guard !sending, encoding == 0, ready else { return }
    let snapshot = input.capture(draft)
    guard draft.hasContent else { return }
    if snapshot.text.trimmingCharacters(in: .whitespacesAndNewlines) == "/fork",
      snapshot.attachments.isEmpty, model.sessionID != nil
    {
      focused = false
      forkDraft = snapshot
      return
    }
    Task { await run(snapshot) }
  }

  private func fork(before: String?) {
    guard let snapshot = forkDraft else { return }
    Task {
      await run(snapshot, fork: .some(before))
      forkDraft = nil
    }
  }

  private func run(_ snapshot: Draft.Snapshot, fork: String?? = nil) async {
    guard !sending else { return }
    sending = true
    sent += 1
    sendError = nil
    defer { sending = false }
    let selection = current
    let steering = model.running
    let creating = model.sessionID == nil
    let fullAccess = draft.fullAccess
    if let selection, let directory = model.projectDirectory {
      ModelPreferences.shared.rememberModel(selection, directory: directory)
    }
    do {
      switch try await model.run(snapshot, model: selection, fork: fork) {
      case .sent:
        input.acknowledge(snapshot, in: draft)
        if creating, fullAccess { await model.setFullAccess(true) }
        // Like OpenCode's app: a message sent mid-run steers, which waits for blocking calls to
        // end, so move them to the background and let the agent read it at its next step.
        if steering, !model.blockingWork.isEmpty { await moveToBackground() }
      case .acknowledged:
        input.acknowledge(snapshot, in: draft)
      case .restored(let text, let attachments, let mentions):
        if draft.restore(snapshot, text: text, attachments: attachments, mentions: mentions) {
          focusAtEnd()
        }
      case .forkPicker:
        forkDraft = snapshot
      case .newThread:
        input.acknowledge(snapshot, in: draft)
        navigation.newThread?()
      case .opened(let id):
        input.acknowledge(snapshot, in: draft)
        navigation.openSession?(id)
      case .exported(let url):
        input.acknowledge(snapshot, in: draft)
        focused = false
        exported = ExportFile(url: url)
      }
    } catch {
      sendError = "\(error.localizedDescription) Your draft is kept."
    }
  }

  private func stop() async {
    guard !stopping else { return }
    stopping = true
    await model.stop()
    stopping = false
  }

  private func moveToBackground() async {
    guard !moving else { return }
    moving = true
    await model.moveToBackground()
    moving = false
  }

  /// Opens a picker (from the "Add to Chat" sheet, once it has gone) with the input disabled
  /// and no text able to take focus until it closes: the photo picker runs in another process
  /// and cancels itself on device if the keyboard or a focused text view comes back over it.
  private func openMedia(_ open: @escaping @MainActor () -> Void) {
    let typing = focused
    focused = false
    mediaOpen = true
    MediaPicker.blocksTextFocus = true
    if typing {
      MediaPicker.afterKeyboardHides(timeout: 1.5, open)
    } else {
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { open() }
    }
  }

  private func pasteImages(_ providers: [NSItemProvider]) {
    if draft.attachments.count >= AttachmentEncoder.maxCount {
      attachError = "Attach up to \(AttachmentEncoder.maxCount) photos per message."
    } else if !attachImages(providers) {
      attachError = "The copied photo couldn’t be read."
    }
  }

  /// Load one pasted or dropped photo at a time and block Send until the whole batch is ready.
  private func attachImages(_ providers: [NSItemProvider]) -> Bool {
    let room = AttachmentEncoder.maxCount - draft.attachments.count
    let images = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.image.identifier) }
    guard room > 0, !images.isEmpty else { return false }
    encoding += 1
    Task {
      defer { encoding -= 1 }
      var failure: String?
      for provider in images.prefix(room) {
        guard let data = await provider.photoData() else {
          failure = "A photo couldn’t be read."
          continue
        }
        do {
          add(try await AttachmentEncoder.encode(data: data))
        } catch {
          failure = error.localizedDescription
        }
      }
      if let failure { attachError = failure }
      if images.count > room { attachError = "Attach up to \(AttachmentEncoder.maxCount) photos per message." }
    }
    return true
  }

  private func attach(_ photos: [Data]) async {
    for data in photos {
      encoding += 1
      defer { encoding -= 1 }
      do {
        add(try await AttachmentEncoder.encode(data: data))
      } catch {
        attachError = error.localizedDescription
      }
    }
  }

  private func attach(_ image: UIImage) async {
    encoding += 1
    defer { encoding -= 1 }
    do {
      add(try await AttachmentEncoder.encode(image))
    } catch {
      attachError = error.localizedDescription
    }
  }

  private func add(_ encoded: AttachmentEncoder.Encoded) {
    let total = draft.attachments.reduce(0) { $0 + $1.bytes } + encoded.jpeg.count
    guard draft.attachments.count < AttachmentEncoder.maxCount else {
      attachError = "Attach up to \(AttachmentEncoder.maxCount) photos per message."
      return
    }
    guard total <= AttachmentEncoder.maxTotalBytes else {
      attachError = "Photos must total 80 MB or less per message."
      return
    }
    attachError = nil
    draft.attachments.append(DraftAttachment(encoded))
  }
}
