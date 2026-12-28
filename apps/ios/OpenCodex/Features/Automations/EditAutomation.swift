import SwiftUI

/// Keep the original trigger untouched unless the user edits the schedule. Day and cron
/// schedules use the automation's wall clock; absolute dates use the phone's time zone.
private struct ScheduleEditor: Equatable {
  enum Kind: String, CaseIterable {
    case once = "Once", every = "Interval", days = "Days", cron = "Cron"
  }
  var kind: Kind = .cron
  var cron = "0 9 * * 1-5"
  var days: Set<Int> = [1, 2, 3, 4, 5]
  var time: Date = Calendar.current.date(bySettingHour: 9, minute: 0, second: 0, of: Date()) ?? Date()
  var once = Date().addingTimeInterval(3600)
  var count = "1"
  var unit = "hours"

  init(_ job: Automation) {
    switch job.trigger.type {
    case "at":
      kind = .once
      if let date = job.once { once = date }
    case "every":
      kind = .every
      let fields = (job.trigger.every ?? "").split(separator: " ")
      if fields.count == 2 {
        count = String(fields[0])
        unit = fields[1].hasSuffix("s") ? String(fields[1]) : "\(fields[1])s"
      }
    case "cron":
      guard let raw = job.trigger.cron else { return }
      cron = raw
      let parts = raw.split(separator: " ")
      guard parts.count == 5, parts[2] == "*", parts[3] == "*",
        let minute = Int(parts[0]), let hour = Int(parts[1]),
        (0...59).contains(minute), (0...23).contains(hour),
        let date = Calendar.current.date(bySettingHour: hour, minute: minute, second: 0, of: Date())
      else { return }
      var selected = Set<Int>()
      if parts[4] == "*" {
        selected = Set(0...6)
      } else {
        for item in parts[4].split(separator: ",") {
          let pair = item.split(separator: "-")
          guard (1...2).contains(pair.count), let first = Int(pair[0]), let last = Int(pair[pair.count - 1]),
            first >= 0, first <= last, last <= 6 else { return }
          selected.formUnion(first...last)
        }
      }
      kind = .days
      days = selected
      time = date
    default: break
    }
  }

  func trigger(_ job: Automation) throws -> [String: String] {
    var value: [String: String] = [:]
    value["tz"] = job.trigger.tz
    switch kind {
    case .once:
      guard once > Date() else { throw EditError("Pick a time in the future.") }
      value["type"] = "at"
      value["at"] = once.ISO8601Format()
    case .every:
      let units = ["seconds": 1, "minutes": 60, "hours": 3600, "days": 86400]
      guard let number = Int(count), let scale = units[unit], number > 0, number <= Int.max / scale
      else { throw EditError("Enter a positive whole number.") }
      let code = job.type == "code"
      guard number * scale >= (code ? 15 : 60) else {
        throw EditError(code ? "Run it at most every 15 seconds." : "Run it at most once a minute.")
      }
      value["type"] = "every"
      value["every"] = "\(number) \(number == 1 ? String(unit.dropLast()) : unit)"
    case .days:
      guard !days.isEmpty else { throw EditError("Pick at least one day.") }
      let selected = days.count == 7 ? "*" : days.sorted().map(String.init).joined(separator: ",")
      let calendar = Calendar.current
      value["type"] = "cron"
      value["cron"] = "\(calendar.component(.minute, from: time)) \(calendar.component(.hour, from: time)) * * \(selected)"
    case .cron:
      let expression = cron.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !expression.isEmpty else { throw EditError("Enter a cron expression.") }
      value["type"] = "cron"
      value["cron"] = expression
    }
    return value
  }
}

private struct EditError: LocalizedError {
  let errorDescription: String?
  init(_ message: String) { errorDescription = message }
}

struct EditAutomation: View {
  let job: Automation
  let save: (AutomationChange) async throws -> Void
  @State private var original: ScheduleEditor
  @Environment(\.dismiss) private var dismiss
  @Environment(\.palette) private var palette
  @State private var name: String
  @State private var source: String
  @State private var schedule: ScheduleEditor
  @State private var end: Date?
  @State private var discard = false
  @State private var saving = false
  @State private var failure: String?

  init(job: Automation, save: @escaping (AutomationChange) async throws -> Void) {
    self.job = job
    self.save = save
    let original = ScheduleEditor(job)
    _original = State(initialValue: original)
    _schedule = State(initialValue: original)
    _name = State(initialValue: job.name)
    _source = State(initialValue: job.action?.body ?? "")
    _end = State(initialValue: job.expires.map(Automation.date))
  }

  private var changed: Bool {
    name != job.name || source != job.action?.body || schedule != original || end != job.expires.map(Automation.date)
  }

  var body: some View {
    NavigationStack {
      Form {
        Section("Name") { TextField("Name", text: $name, axis: .vertical) }
        if let action = job.action {
          Section {
            TextEditor(text: $source)
              .font(action.type == "prompt" ? .body : .footnote.monospaced())
              .autocorrectionDisabled(action.type != "prompt")
              .textInputAutocapitalization(action.type == "prompt" ? .sentences : .never)
              .frame(minHeight: 120)
              .disabled(job.trigger.type == "event")
              .accessibilityLabel(action.label)
          } header: { Text(action.label) } footer: {
            if source != action.body && (action.type != "prompt" || job.agent != nil) {
              Text("This change may need approval in its chat before it can be saved.")
            }
          }
        }
        scheduleSection
        Section {
          Toggle("Ends", isOn: Binding(
            get: { end != nil }, set: { end = $0 ? Date().addingTimeInterval(86400) : nil }))
          if let binding = Binding($end) { DatePicker("End date", selection: binding) }
        }
      }
      .disabled(saving)
      .scrollDismissesKeyboard(.interactively)
      .navigationTitle("Edit automation")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Cancel", role: .cancel) { if changed { discard = true } else { dismiss() } }
            .disabled(saving)
        }
        ToolbarItem(placement: .confirmationAction) {
          Button("Save", role: .confirm) { Task { await submit() } }.disabled(!changed || saving)
        }
      }
      .confirmationDialog("Discard your changes?", isPresented: $discard, titleVisibility: .visible) {
        Button("Discard changes", role: .destructive) { dismiss() }
        Button("Keep editing", role: .cancel) {}
      }
      .alert("Couldn’t save automation", isPresented: Binding(
        get: { failure != nil }, set: { if !$0 { failure = nil } })
      ) { Button("OK", role: .cancel) {} } message: { Text(failure ?? "") }
    }
    .interactiveDismissDisabled(changed || saving)
  }

  private var scheduleSection: some View {
    Section {
      if job.trigger.type == "event" {
        Text(job.schedule)
      } else {
        Picker("Schedule", selection: $schedule.kind) {
          ForEach(ScheduleEditor.Kind.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        .tint(.primary)
        switch schedule.kind {
        case .once:
          DatePicker("Once", selection: $schedule.once)
        case .every:
          HStack {
            Text("Every")
            TextField("Interval", text: $schedule.count).keyboardType(.numberPad).multilineTextAlignment(.trailing)
            Picker("Unit", selection: $schedule.unit) {
              ForEach(["seconds", "minutes", "hours", "days"], id: \.self) { unit in
                if unit != "seconds" || job.type == "code" || original.unit == "seconds" {
                  Text(schedule.count == "1" ? String(unit.dropLast()) : unit).tag(unit)
                }
              }
            }.labelsHidden().tint(.primary)
          }
        case .days:
          HStack(spacing: 0) {
            ForEach(0..<7) { day in
              let selected = schedule.days.contains(day)
              Button {
                if selected { schedule.days.remove(day) } else { schedule.days.insert(day) }
              } label: {
                Text(Calendar.current.veryShortStandaloneWeekdaySymbols[day])
                  .font(.subheadline.weight(.semibold))
                  .frame(width: 34, height: 34)
                  .foregroundStyle(palette.color(selected ? "on-primary" : "text"))
                  .background(selected ? palette.color("primary") : .clear, in: .circle)
                  .frame(maxWidth: .infinity, minHeight: 44).contentShape(.rect)
              }
              .buttonStyle(.plain)
              .accessibilityLabel(Calendar.current.weekdaySymbols[day])
              .accessibilityAddTraits(selected ? .isSelected : [])
            }
          }
          DatePicker("Time", selection: $schedule.time, displayedComponents: .hourAndMinute)
        case .cron:
          TextField("Cron expression", text: $schedule.cron)
            .font(.body.monospaced()).autocorrectionDisabled().textInputAutocapitalization(.never)
        }
      }
    } footer: {
      if job.trigger.type == "event" {
        Text("To change the event or what it does, ask in the chat that created this watch.")
      } else if schedule.kind == .cron {
        Text("Minute, hour, day of the month, month and weekday, in \(job.tz).")
      } else if schedule.kind == .days {
        Text(job.tz)
      }
    }
  }

  private func submit() async {
    guard changed, !saving, var action = job.action else { return }
    saving = true
    defer { saving = false }
    do {
      var change = AutomationChange()
      let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmed.isEmpty else { throw EditError("Enter a name.") }
      if name != job.name { change.name = trimmed }
      if source != action.body {
        guard !source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
          throw EditError("\(action.label) can’t be empty.")
        }
        switch action.type {
        case "code": action.code = source
        case "shell": action.command = source
        default: action.prompt = source
        }
        change.action = action
      }
      if schedule != original { change.trigger = try schedule.trigger(job) }
      if end != job.expires.map(Automation.date) {
        if let end, end <= Date() { throw EditError("Pick an end date in the future.") }
        change.expires = end.map { .string($0.ISO8601Format()) } ?? .bool(false)
      }
      try await save(change)
    } catch { failure = error.localizedDescription }
  }
}
