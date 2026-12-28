import SwiftUI

struct AutomationDetail: View {
  let client: GatewayClient
  let events: EventHub
  let id: String
  let open: (ChatRoute) -> Void
  @Environment(\.palette) private var palette
  @Environment(\.dismiss) private var dismiss
  @Environment(\.scenePhase) private var phase
  @State private var job: Automation?
  @State private var error: Error?
  @State private var mutationError: String?
  @State private var busy: String?
  @State private var deleting = false
  @State private var editable = false
  @State private var editing: Automation?
  @State private var replace: AutomationDraft?
  @State private var clock = AutomationClock()
  @State private var refresh = 0
  @State private var runs: [AutomationRun] = []
  @State private var historySession: String?
  @State private var runsFailed = false
  @State private var historyRevision = 0
  @State private var subscription: Subscription?

  var body: some View {
    Group {
      if let job {
        detail(job)
          .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
              Menu("Automation actions", systemImage: "ellipsis") {
                if editable, job.action != nil {
                  Button("Edit", systemImage: "pencil") { editing = job }
                }
                if job.lastOutcome == "failed" { fixButton(job) }
                Divider()
                Button("Delete…", systemImage: "trash", role: .destructive) { deleting = true }
              }
              .disabled(busy != nil)
            }
          }
          .alert("Delete automation?", isPresented: $deleting) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) { change("delete") }
          } message: { Text("Delete “\(job.name)”? This can’t be undone.") }
      } else if let error {
        AutomationFailure(error: error) { refresh += 1 }
      } else {
        PanelLoading("Loading automation…")
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(palette.color("surface").ignoresSafeArea())
    .navigationTitle("Automation")
    .navigationBarTitleDisplayMode(.inline)
    .confirmReplacement($replace, open: open)
    .sheet(item: $editing) { original in
      EditAutomation(job: original) { changes in
        job = try await client.editAutomation(id, changes: changes)
        mutationError = nil
        editing = nil
      }
    }
    .task(id: events.live) {
      if let version = try? await client.connection().version {
        editable = version.compare("2.6", options: .numeric) != .orderedAscending
      }
    }
    .onAppear {
      subscription = events.subscribe { event in
        guard event.type.hasPrefix("session.execution."), event.type != "session.execution.started",
          let session = event.sessionID, session == job?.historyID else { return }
        historyRevision += 1
      }
    }
    .onDisappear { subscription = nil }
    .task(id: "\(phase):\(events.live):\(job?.historyID ?? ""):\(job?.runCount ?? 0):\(historyRevision)") {
      guard phase == .active, let session = job?.historyID else { return }
      await loadHistory(session)
    }
    .pollAutomations(events: events, active: phase == .active && editing == nil && busy == nil, scope: refresh) {
      do {
        let snapshot: Automation = try await client.get("/automations/\(id)")
        guard !Task.isCancelled else { return nil }
        if job != snapshot { job = snapshot }
        error = nil
      } catch {
        guard !Task.isCancelled else { return nil }
        self.error = error
        if let failure = error as? GatewayError, [404, 422].contains(failure.status) {
          job = nil
          return nil
        }
      }
      clock.now = Date()
      return job?.running == true ? 1 : 5
    }
  }

  /// Chat turns can finish after delivery. Read history on delivery, idle and reconnect,
  /// independently of the scheduler's status poll and of which list cells are on screen.
  private func loadHistory(_ session: String) async {
    if historySession != session {
      historySession = session
      runs = []
      runsFailed = false
    }
    do {
      let items: [AutomationRun] = try await client.get("/automations/\(id)/runs", ["sessionID": session])
      guard !Task.isCancelled else { return }
      runs = items
      runsFailed = false
    } catch {
      if !Task.isCancelled { runsFailed = true }
    }
  }

  private func detail(_ job: Automation) -> some View {
    List {
      Section {
        VStack(alignment: .leading, spacing: 10) {
          Text(job.name).font(.title2.bold()).fixedSize(horizontal: false, vertical: true)
          HStack(spacing: 7) {
            Image(systemName: "folder")
            Text(job.project).lineLimit(1)
            if let destination = job.destination {
              Text("/")
              chat(destination)
            }
            if let agent = job.agent { Text("/ New \(agent) subagent") }
          }
          .font(.subheadline).foregroundStyle(palette.color("text-secondary"))
          controls(job)
          if let mutationError { Text(mutationError).foregroundStyle(palette.color("error")) }
          if let error {
            Button("Refresh failed: \(error.localizedDescription) Retry") { refresh += 1 }
              .foregroundStyle(palette.color("error"))
          }
        }
        .buttonStyle(.borderless)
        .listRowInsets(EdgeInsets(top: 0, leading: 4, bottom: 0, trailing: 4))
        .listRowBackground(Color.clear)
      }
      Section {
        LabeledContent("Schedule", value: job.frequency)
        if let end = job.expires {
          LabeledContent(job.status == "done" ? "Expiry" : "Ends", value: Automation.stamp(end))
        }
        let scheduled = job.status == "active" && job.trigger.type != "event"
          && busy != "run" && job.running != true
        LabeledContent(scheduled ? "Next run" : "Status") {
          VStack(alignment: .trailing, spacing: 2) {
            if busy == "run" {
              Text("Running now")
            } else {
              AutomationCountdown(job: job, clock: clock).fontWeight(.medium)
              if let due = job.nextDueAt, scheduled,
                due <= (job.expires ?? .infinity) {
                Text(Automation.stamp(due)).font(.footnote)
              }
            }
          }
        }
        LabeledContent("Last run") { AutomationResult(job: job) }
        LabeledContent("Total runs", value: "\(job.runCount)")
      }
      .font(.subheadline)
      .panelRow(palette)
      if job.lastOutcome == "failed" {
        Section {
          if let output = job.lastOutput, !output.isEmpty {
            AutomationSource(title: "Error", text: output, failure: true)
          }
          fixButton(job)
        } header: {
          Text(job.status == "paused" ? "Paused after a failure" : "Last run failed")
            .foregroundStyle(palette.color("error"))
        }
        .panelRow(palette)
      } else if let prompted = job.prompted {
        if prompted != job.destination {
          Section("Prompt sent to") { chat(prompted) }.panelRow(palette)
        }
      } else if let output = job.lastOutput, !output.isEmpty {
        AutomationSource(title: "Last output", text: output).panelRow(palette)
      }
      if let session = job.historyID, historySession == session, runsFailed || !runs.isEmpty {
        Section("Recent chat runs") {
          if runsFailed {
            Button("Couldn’t load recent chat runs. Retry") { historyRevision += 1 }
          }
          ForEach(runs, id: \.messageID) { run in
            NavigationLink(value: ChatRoute.session(session)) { AutomationRunRow(run: run) }
              .accessibilityHint("Open in chat")
          }
        }
        .panelRow(palette)
      }
      if let action = job.action {
        Section {
          AutomationSource(title: action.label, text: action.body, prompt: action.type == "prompt")
          if let args = action.args { AutomationSource(title: "Arguments", text: args.text) }
          if let filters = job.trigger.args { AutomationSource(title: "Event filters", text: filters.text) }
        }
        .panelRow(palette)
      }
      Section {
        LabeledContent("Created", value: Automation.date(job.time.created).formatted(date: .abbreviated, time: .shortened))
        if let source = job.sessionID, source != job.destination { chat(source) }
        HStack {
          Text(verbatim: job.directory).font(.footnote.monospaced()).textSelection(.enabled)
          Spacer()
          AutomationCopy(text: job.directory, title: "directory")
        }
      }
      .font(.subheadline)
      .panelRow(palette)
    }
    .panelList(palette)
    .foregroundStyle(palette.color("text"))
    .listSectionSpacing(18)
    .refreshable { refresh += 1; historyRevision += 1 }
  }

  private func chat(_ session: String) -> some View {
    AutomationChatLink(client: client, session: session) { open(.session(session)) }
  }

  private func fixButton(_ job: Automation) -> some View {
    Button("Fix in chat", systemImage: "bubble.left.and.text.bubble.right") {
      let output = job.lastOutput?.trimmingCharacters(in: .whitespacesAndNewlines).suffix(2000) ?? ""
      let message = "Fix the failing automation “\(job.name)” (\(id))."
        + (output.isEmpty ? "" : "\n\nError:\n\(output)")
      AutomationDraft(directory: job.directory, text: message).start(replace: $replace, open: open)
    }
  }

  private func controls(_ job: Automation) -> some View {
    HStack(spacing: 12) {
      if job.status == "active" {
        if job.trigger.type != "event" {
          let running = busy == "run" || job.running == true
          Button { change("run") } label: {
            Label(running ? "Running…" : "Run now", systemImage: "play.fill")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.glassProminent)
          .tint(palette.color("primary"))
          .foregroundStyle(palette.color("on-primary"))
          .disabled(running)
        }
        Button { change("pause") } label: {
          Label("Pause", systemImage: "pause.fill").frame(maxWidth: .infinity)
        }
        .buttonStyle(.glass)
      } else if job.status == "paused" {
        Button { change("resume") } label: {
          Label("Resume", systemImage: "play.fill").frame(maxWidth: .infinity)
        }
        .buttonStyle(.glassProminent)
        .tint(palette.color("primary"))
        .foregroundStyle(palette.color("on-primary"))
      }
    }
    .controlSize(.large)
    .font(.subheadline.weight(.semibold))
    .disabled(busy != nil)
  }

  private func change(_ operation: String) {
    guard busy == nil else { return }
    busy = operation
    mutationError = nil
    Task {
      defer { busy = nil }
      do {
        if operation == "delete" {
          _ = try await client.delete("/automations/\(id)", as: OK.self)
          dismiss()
        } else {
          job = try await client.changeAutomation(id, operation: operation)
        }
      } catch { mutationError = error.localizedDescription }
    }
  }
}

private struct AutomationChatLink: View {
  let client: GatewayClient
  let session: String
  let open: () -> Void
  @State private var title = "Open chat"
  @Environment(\.palette) private var palette

  var body: some View {
    Button(action: open) {
      HStack(spacing: 5) {
        Text(title).multilineTextAlignment(.leading)
        Image(systemName: "arrow.up.right").font(.caption)
      }
    }
      .font(.subheadline)
      .foregroundStyle(palette.color("link"))
      .task(id: session) {
        do { title = try await client.session(session).title ?? "Untitled chat" }
        catch { if !Task.isCancelled { title = "Chat unavailable" } }
      }
  }
}

private struct AutomationRunRow: View {
  let run: AutomationRun
  @Environment(\.palette) private var palette

  var body: some View {
    let success = run.outcome == "succeeded"
    HStack(spacing: 10) {
      Image(systemName: success ? "checkmark.circle" : run.outcome == nil ? "paperplane" : "exclamationmark.circle")
        .foregroundStyle(palette.color(success ? "success" : run.outcome == "failed" ? "error" : "text-secondary"))
      VStack(alignment: .leading, spacing: 3) {
        Text("Run \(run.run) · \(run.outcome?.capitalized ?? "Sent")").font(.subheadline.weight(.medium))
        Text([run.trigger, run.duration.map(AutomationRun.elapsed)].compactMap { $0 }.joined(separator: " · "))
          .font(.footnote).foregroundStyle(palette.color("text-secondary"))
      }
      Spacer()
      Text(Automation.stamp(run.started)).font(.caption).foregroundStyle(palette.color("text-secondary"))
    }
  }
}

private struct AutomationSource: View {
  let title: String
  let text: String
  var prompt = false
  var failure = false
  @State private var expanded: Bool?
  @Environment(\.palette) private var palette

  var body: some View {
    let shown = expanded ?? (failure || (text.utf8.count <= 450 && text.split(separator: "\n").count < 10))
    VStack(alignment: .leading, spacing: 4) {
      HStack {
        Button {
          withAnimation(.snappy) { expanded = !shown }
        } label: {
          HStack {
            Image(systemName: "chevron.right")
              .font(.caption.bold()).rotationEffect(.degrees(shown ? 90 : 0))
            Text(title).font(.subheadline.weight(.semibold))
            Spacer()
          }.frame(minHeight: 44).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityValue(shown ? "Expanded" : "Collapsed")
        AutomationCopy(text: text, title: title)
      }
      if shown {
        content
          .font(prompt ? .subheadline : .footnote.monospaced())
          .foregroundStyle(palette.color(failure ? "error" : "text"))
          .fixedSize(horizontal: false, vertical: true)
          .textSelection(.enabled)
          .padding(.bottom, 8)
      }
    }
  }

  private var content: Text {
    if prompt, text.utf8.count <= 50_000,
      let formatted = try? AttributedString(
        markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))
    {
      return Text(formatted)
    }
    return Text(verbatim: text)
  }
}

private struct AutomationCopy: View {
  let text: String
  let title: String
  @State private var copied = false
  var body: some View {
    Button(copied ? "Copied" : "Copy \(title)", systemImage: copied ? "checkmark" : "doc.on.doc") {
      UIPasteboard.general.string = text
      copied = true
    }
    .buttonStyle(.borderless)
    .labelStyle(.iconOnly)
    .frame(width: 44, height: 44)
    .task(id: copied) {
      if copied {
        try? await Task.sleep(for: .seconds(2))
        copied = false
      }
    }
  }
}
