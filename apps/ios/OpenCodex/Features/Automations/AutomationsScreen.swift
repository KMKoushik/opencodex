import SwiftUI

/// SwiftUI cancels the task when another screen covers this one. Restart on reconnect,
/// foregrounding or a change of scope; never stack refreshes when the tunnel is slow.
private struct PollKey<Key: Equatable>: Equatable {
  let active: Bool
  let live: Bool
  let scope: Key
}

extension View {
  func pollAutomations(
    events: EventHub, active: Bool, scope: some Equatable,
    refresh: @escaping @MainActor () async -> Int?
  ) -> some View {
    task(id: PollKey(active: active, live: events.live, scope: scope)) {
      guard active else { return }
      while !Task.isCancelled, let seconds = await refresh() {
        do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
      }
    }
  }
}

struct AutomationFailure: View {
  let error: Error
  let retry: () -> Void

  var body: some View {
    let status = (error as? GatewayError)?.status
    let offline = status == 503 || error is URLError
    PanelUnavailable(
      offline ? "Connect to OpenCode to see automations" : "Couldn’t load automations",
      systemImage: offline ? "wifi.slash" : "clock.badge.exclamationmark",
      message: error.localizedDescription
    ) {
      Button("Retry", action: retry).buttonStyle(.bordered)
    }
  }
}

/// Both entry points use the project's ordinary unsent draft, including its revision guard.
struct AutomationDraft: Identifiable {
  let directory: String
  let text: String
  var id: String { directory }
  var key: String { DraftStore.key(sessionID: nil, directory: directory) }

  func start(replace: Binding<AutomationDraft?>, open: (ChatRoute) -> Void) {
    let draft = DraftStore.shared.draft(key)
    if (!draft.text.isEmpty && draft.text != text) || !draft.attachments.isEmpty || !draft.quotes.isEmpty {
      replace.wrappedValue = self
    } else {
      fill(open)
    }
  }

  func fill(_ open: (ChatRoute) -> Void) {
    let draft = DraftStore.shared.draft(key)
    draft.acknowledge(draft.capture())
    DraftStore.shared.fill(key, text: text)
    open(.new(directory: directory))
  }
}

extension View {
  func confirmReplacement(_ draft: Binding<AutomationDraft?>, open: @escaping (ChatRoute) -> Void) -> some View {
    alert(
      "Replace unsent draft?",
      isPresented: Binding(get: { draft.wrappedValue != nil }, set: { if !$0 { draft.wrappedValue = nil } }),
      presenting: draft.wrappedValue
    ) { replacement in
      Button("Replace draft", role: .destructive) { replacement.fill(open) }
      Button("Cancel", role: .cancel) {}
    } message: { _ in
      Text("This replaces the text, quotes and attachments in your unsent thread.")
    }
  }
}

/// The overview poll drives one clock. Only visible countdown labels observe its ticks.
@Observable final class AutomationClock {
  var now = Date()
}

struct AutomationCountdown: View {
  let job: Automation
  let clock: AutomationClock
  @Environment(\.palette) private var palette

  var body: some View {
    let label = job.timing(at: clock.now)
    Text(label)
      .monospacedDigit()
      .foregroundStyle(palette.color(
        label.hasPrefix("Overdue") ? "warning" : job.running == true ? "success" : "text"))
  }
}

struct AutomationResult: View {
  let job: Automation
  @Environment(\.palette) private var palette

  var body: some View {
    HStack(spacing: 6) {
      Circle().fill(palette.color(job.resultTone)).frame(width: 7, height: 7)
      Text(job.result)
      if let time = job.lastRunAt {
        Text("· \(Automation.stamp(time))").foregroundStyle(palette.color("text-secondary"))
      }
    }
    .accessibilityElement(children: .combine)
  }
}

struct AutomationsScreen: View {
  let client: GatewayClient
  let events: EventHub
  let open: (ChatRoute) -> Void
  @Environment(\.palette) private var palette
  @Environment(\.scenePhase) private var phase
  @State private var jobs: [Automation]?
  @State private var error: Error?
  @State private var search = ""
  @State private var query = ""
  @State private var bodySearch = ""
  @State private var project = ""
  @State private var status = ""
  @State private var titles: [String: String] = [:]
  @State private var limit = 30
  @State private var target: String?
  @State private var replace: AutomationDraft?
  @State private var clock = AutomationClock()
  @State private var revision = 0
  @State private var retry = 0

  private let groups = ["active", "paused", "done"]
  private func label(_ group: String) -> String { group == "done" ? "Completed" : group.capitalized }
  private var folder: String? { project.isEmpty ? jobs?.first?.directory : project }
  private var filtered: Bool { !project.isEmpty || !status.isEmpty }

  var body: some View {
    Group {
      if let jobs, !jobs.isEmpty {
        index(jobs)
      } else if let error {
        AutomationFailure(error: error) { retry += 1 }
      } else if jobs != nil {
        PanelUnavailable(
          "No automations yet", systemImage: "clock",
          message: "Schedule a one-time reminder or a recurring check. Type /automation in a chat and describe what to do and when."
        ) {
          if let target {
            newButton(target)
              .buttonStyle(.glassProminent)
              .controlSize(.large)
              .tint(palette.color("primary"))
              .foregroundStyle(palette.color("on-primary"))
          }
        }
      } else {
        PanelLoading("Loading automations…")
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(palette.color("surface").ignoresSafeArea())
    .navigationTitle("Automations")
    .navigationBarTitleDisplayMode(.inline)
    .toolbar {
      if let jobs, !jobs.isEmpty {
        ToolbarItem(placement: .topBarTrailing) { filters(jobs) }
        if let target {
          ToolbarItem(placement: .topBarTrailing) { newButton(target) }
        }
      }
    }
    .confirmReplacement($replace, open: open)
    .task(id: search) {
      let needle = search.trimmingCharacters(in: .whitespacesAndNewlines)
      if !needle.isEmpty { try? await Task.sleep(for: .milliseconds(250)) }
      guard !Task.isCancelled else { return }
      limit = 30
      query = needle
    }
    .task(id: PollKey(active: jobs != nil && phase == .active, live: events.live, scope: folder)) {
      guard jobs != nil, phase == .active else { return }
      target = nil
      let directory = try? await client.automationDraft(folder)
      if !Task.isCancelled { target = directory }
    }
    .pollAutomations(events: events, active: phase == .active, scope: "\(retry):\(query)") {
      await load()
      if (error as? GatewayError)?.status == 422 { return nil }
      return jobs?.contains { $0.running == true } == true ? 1 : 5
    }
  }

  private func newButton(_ directory: String) -> some View {
    Button("New automation", systemImage: "plus") {
      AutomationDraft(directory: directory, text: "/automation Summarize open PRs every weekday at 9 AM")
        .start(replace: $replace, open: open)
    }
  }

  private func filters(_ jobs: [Automation]) -> some View {
    Menu {
      Picker("Status", selection: $status) {
        Text("All statuses").tag("")
        ForEach(groups, id: \.self) { group in Text(label(group)).tag(group) }
      }
      Picker("Project", selection: $project) {
        Text("All projects").tag("")
        ForEach(Set(jobs.map(\.directory)).sorted(), id: \.self) { folder in
          Text((folder as NSString).lastPathComponent).tag(folder)
        }
      }
    } label: {
      Label("Filter", systemImage: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease")
    }
    .onChange(of: project) { limit = 30 }
    .onChange(of: status) { limit = 30 }
  }

  private func index(_ jobs: [Automation]) -> some View {
    let scoped = jobs.filter {
      (project.isEmpty || $0.directory == project) && (status.isEmpty || $0.status == status)
    }
    let entries = scoped.filter { job in
      query.isEmpty || (query == bodySearch && job.matchesBody == true) ||
        [job.name, job.id, job.directory, job.frequency, job.sessionID, job.agent, job.target,
         job.type, job.lastOutcome, job.destination.flatMap { titles[$0] }]
          .contains { $0?.localizedCaseInsensitiveContains(query) == true }
    }
    let visible = entries.prefix(limit)
    let ids = Set((scoped.prefix(limit) + visible).compactMap(\.destination))
    let more = !query.isEmpty && scoped.dropFirst(limit).contains {
      if let id = $0.destination { return titles[id] == nil }
      return false
    }
    return List {
      if let error {
        Button("Refresh failed: \(error.localizedDescription) Retry") { retry += 1 }
          .foregroundStyle(palette.color("error"))
      }
      if filtered {
        Button { project = ""; status = "" } label: {
          Label([project.isEmpty ? nil : (project as NSString).lastPathComponent,
                 status.isEmpty ? nil : label(status)].compactMap { $0 }.joined(separator: " · "),
                systemImage: "xmark.circle.fill")
        }.panelRow(palette)
      }
      ForEach(groups, id: \.self) { group in
        let rows = visible.filter { $0.status == group }
        if !rows.isEmpty {
          Section(label(group)) {
            ForEach(rows) { job in
              NavigationLink(value: AutomationRoute(id: job.id)) {
                AutomationRow(job: job, title: job.destination.flatMap { titles[$0] }, clock: clock)
              }
              .panelRow(palette)
              .accessibilityIdentifier("automation.\(job.id)")
            }
          }
        }
      }
      if entries.isEmpty {
        PanelUnavailable(more ? "No matches so far" : "No matching automations", systemImage: "magnifyingglass") {
          Button("Clear filters") { project = ""; status = ""; search = "" }
        }.listRowBackground(Color.clear)
      }
      if entries.count > limit || more {
        Button(entries.count > limit ? "Show more" : "Search more chat titles") { limit += 30 }
          .panelRow(palette)
      }
    }
    .panelList(palette)
    .searchable(text: $search, prompt: "Search automations")
    .refreshable {
      titles = [:]
      await load()
      await loadTitles(ids)
    }
    .task(id: PollKey(active: phase == .active, live: events.live, scope: ids)) {
      if phase == .active { await loadTitles(ids) }
    }
  }

  private func load() async {
    revision += 1
    let request = revision
    do {
      let snapshot = try await client.automations(search: query)
      guard !Task.isCancelled, revision == request else { return }
      if jobs != snapshot { jobs = snapshot }
      bodySearch = query
      error = nil
    } catch {
      guard !Task.isCancelled, revision == request else { return }
      self.error = error
    }
    clock.now = Date()
  }

  private func loadTitles(_ ids: Set<String>) async {
    let missing = ids.filter { titles[$0] == nil }.sorted()
    for offset in stride(from: 0, to: missing.count, by: 4) {
      guard !Task.isCancelled else { return }
      await withTaskGroup(of: (String, String).self) { group in
        for id in missing.dropFirst(offset).prefix(4) {
          group.addTask { [client] in
            do { return (id, try await client.session(id).title ?? "Untitled chat") }
            catch { return (id, "Chat unavailable") }
          }
        }
        for await (id, title) in group where !Task.isCancelled { titles[id] = title }
      }
    }
  }
}

private struct AutomationRow: View {
  let job: Automation
  let title: String?
  let clock: AutomationClock
  @Environment(\.palette) private var palette

  var body: some View {
    let chat = job.agent.map { "\($0) subagent" } ?? title
    VStack(alignment: .leading, spacing: 5) {
      Text(job.name)
        .font(.headline)
        .fixedSize(horizontal: false, vertical: true)
        .foregroundStyle(palette.color("text"))
      HStack(spacing: 6) {
        Image(systemName: job.icon)
        Text([job.project, chat].compactMap { $0 }.joined(separator: " / ")).lineLimit(1)
      }
      Text(job.frequency)
        .font(.subheadline)
        .foregroundStyle(palette.color("text"))
        .padding(.top, 3)
      if let expires = job.expires, job.status != "done" {
        Text("Ends \(Automation.stamp(expires).replacingOccurrences(of: "Today,", with: "today at"))")
      }
      ViewThatFits(in: .horizontal) {
        HStack { AutomationResult(job: job); Spacer(minLength: 8); timing }
          .fixedSize(horizontal: false, vertical: true)
        VStack(alignment: .leading, spacing: 4) { AutomationResult(job: job); timing }
      }
      .padding(.top, 3)
    }
    .font(.footnote)
    .foregroundStyle(palette.color("text-secondary"))
    .padding(.vertical, 6)
    .alignmentGuide(.listRowSeparatorLeading) { _ in 0 }
    .accessibilityElement(children: .combine)
  }

  @ViewBuilder private var timing: some View {
    if job.status == "active" || job.running == true {
      AutomationCountdown(job: job, clock: clock).fontWeight(.semibold)
    } else {
      Text("\(job.runCount) \(job.runCount == 1 ? "run" : "runs")")
    }
  }
}
