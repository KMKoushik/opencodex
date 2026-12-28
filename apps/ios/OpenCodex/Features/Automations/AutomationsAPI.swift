import Foundation

struct AutomationRoute: Hashable {
  let id: String
}

/// `/automations?sessionID=…` omits even the directory and trigger.
nonisolated struct ChatAutomation: Decodable, Identifiable, Equatable, Sendable {
  let id: String
  let name: String
  let schedule: String
  let status: String
  let running: Bool?
  let nextDueAt: Millis?

  let lastOutcome: String?

  func timing(at now: Date) -> String {
    if running == true { return "Running now" }
    if status == "paused" { return "Paused" }
    if status == "done" { return "Completed" }
    return nextDueAt.map { Automation.next($0, now: now) } ?? "Waiting"
  }
}

/// The list and detail share the same schedule. Only the detail includes the action and output.
nonisolated struct Automation: Decodable, Identifiable, Equatable, Sendable {
  struct Time: Decodable, Equatable, Sendable {
    let created: Millis
    let updated: Millis
  }
  struct Trigger: Decodable, Equatable, Sendable {
    let type: String
    let tz: String?
    let at: String?
    let cron: String?
    let every: String?
    let args: JSONValue?
  }
  struct Action: Codable, Equatable, Sendable {
    let type: String
    var command: String?
    var prompt: String?
    var code: String?
    let args: JSONValue?
    let to: [String: String]?

    var body: String { command ?? prompt ?? code ?? "" }
    var label: String {
      switch type {
      case "code": "Script"
      case "shell": "Shell command"
      default: "Prompt"
      }
    }
  }
  let id: String
  let name: String
  let directory: String
  let sessionID: String?
  let schedule: String
  let tz: String
  let trigger: Trigger
  let status: String
  let nextDueAt: Millis?
  let expires: Millis?
  let running: Bool?
  let runCount: Int
  let lastRunAt: Millis?
  let lastOutcome: String?
  let time: Time
  let action: Action?
  let lastOutput: String?
  let kind: String?
  let subagent: String?
  let target: String?
  let matchesBody: Bool?

  var type: String { action?.type ?? kind ?? "" }
  var agent: String? { action?.to?["subagent"] ?? subagent }
  var destination: String? { action?.to?["session"] ?? target ?? (agent == nil ? sessionID : nil) }
  var prompted: String? {
    guard let output = lastOutput?.trimmingCharacters(in: .whitespacesAndNewlines),
      output.hasPrefix("Prompted ses_") else { return nil }
    let id = output.dropFirst("Prompted ".count)
    guard id.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }) else { return nil }
    return String(id)
  }
  var historyID: String? { runCount > 0 && type != "shell" ? prompted ?? destination : nil }
  var project: String { (directory as NSString).lastPathComponent }
  var icon: String {
    switch type {
    case "shell": "terminal"
    case "code": "chevron.left.forwardslash.chevron.right"
    default: "message"
    }
  }
  var frequency: String {
    if trigger.type == "at" {
      if let once { return "Once, \(once.formatted(date: .abbreviated, time: .shortened))" }
      return "\(schedule) · \(tz)"
    }
    if trigger.type == "cron", tz != TimeZone.current.identifier, !schedule.hasSuffix(" minutes") {
      return "\(schedule) · \(tz)"
    }
    return schedule
  }
  var result: String {
    switch lastOutcome {
    case "fired": type == "prompt" || prompted != nil ? "Prompt sent" : "Succeeded"
    case "late": "Ran late"
    case nil: running == true ? "In progress" : runCount > 0 ? "No result yet" : "No runs yet"
    default: lastOutcome?.capitalized ?? ""
    }
  }
  var resultTone: String {
    Self.resultTone(lastOutcome)
  }

  static func resultTone(_ outcome: String?) -> String {
    switch outcome {
    case "fired": "success"
    case "failed": "error"
    case "late", "skipped": "warning"
    default: "text-tertiary"
    }
  }

  static func date(_ time: Millis) -> Date { Date(timeIntervalSince1970: time / 1000) }

  var once: Date? {
    if let nextDueAt { return Self.date(nextDueAt) }
    guard var at = trigger.at else { return nil }
    // OpenCode accepts minute precision and omits nextDueAt after completion.
    if at.count >= 16, at.dropFirst(16).first != ":" {
      at.insert(contentsOf: ":00", at: at.index(at.startIndex, offsetBy: 16))
    }
    if let absolute = try? Date(at, strategy: .iso8601) { return absolute }
    guard let zone = TimeZone(identifier: trigger.tz ?? tz) else { return nil }
    let local = Date.ISO8601FormatStyle(timeZone: zone).year().month().day().time(includingFractionalSeconds: false)
    return try? Date(at, strategy: local)
  }

  static func stamp(_ time: Millis) -> String {
    let value = date(time)
    if Calendar.current.isDateInToday(value) { return "Today, \(value.formatted(date: .omitted, time: .shortened))" }
    return value.formatted(.dateTime.month(.abbreviated).day().hour().minute())
  }

  func timing(at now: Date) -> String {
    if running == true { return "Running now" }
    if status == "paused" { return "Paused" }
    if status == "done" { return "Completed" }
    if let expires, Self.date(expires) <= now { return "Expired" }
    if trigger.type == "event" { return "Listening" }
    guard let nextDueAt else { return "Waiting" }
    if let expires, nextDueAt > expires { return "Ends before next run" }
    return Self.next(nextDueAt, now: now)
  }

  static func next(_ due: Millis, now: Date) -> String {
    let seconds = date(due).timeIntervalSince(now)
    if seconds <= 0 && seconds > -30 { return "Due now" }
    let minutes = Int(abs(seconds) / 60)
    let duration: String
    switch minutes {
    case 0: duration = "<1m"
    case 1..<60: duration = "\(minutes)m"
    case 60..<1440:
      duration = "\(minutes / 60)h" + (minutes % 60 > 0 ? " \(minutes % 60)m" : "")
    default:
      let hours = minutes / 60 % 24
      duration = "\(minutes / 1440)d" + (hours > 0 ? " \(hours)h" : "")
    }
    return seconds > 0 ? "In \(duration)" : "Overdue by \(duration)"
  }

  static func ordered(_ a: Automation, _ b: Automation) -> Bool {
    if a.status != b.status { return a.status < b.status }
    if (a.running == true) != (b.running == true) { return a.running == true }
    if a.status == "active", b.status == "active", a.nextDueAt != b.nextDueAt {
      return (a.nextDueAt ?? .infinity) < (b.nextDueAt ?? .infinity)
    }
    if a.time.updated != b.time.updated { return a.time.updated > b.time.updated }
    return a.id < b.id
  }
}

nonisolated struct AutomationRun: Decodable, Sendable {
  let messageID: String
  let run: Int
  let started: Millis
  let dueAt: Millis?
  let late: Bool
  let manual: Bool
  let outcome: String?
  let duration: Millis?

  var trigger: String {
    if manual { return "Manual" }
    if late { return dueAt.map { "\(Self.elapsed(started - $0)) late" } ?? "Late" }
    return "Scheduled"
  }

  static func elapsed(_ ms: Millis) -> String {
    let seconds = Int((ms / 1000).rounded())
    if seconds < 1 { return "<1s" }
    return seconds < 60 ? "\(seconds)s" : "\(seconds / 60)m \(seconds % 60)s"
  }
}

nonisolated struct AutomationChange: Encodable, Sendable {
  var name: String?
  var action: Automation.Action?
  var trigger: [String: String]?
  var expires: JSONValue?
}

nonisolated extension GatewayClient {
  @concurrent func automations(search: String) async throws -> [Automation] {
    let jobs: [Automation] = try await get("/automations", ["search": search.isEmpty ? nil : search])
    return jobs.sorted(by: Automation.ordered)
  }

  func automationDraft(_ directory: String?) async throws -> String? {
    struct Target: Decodable { let directory: String? }
    return try await get("/automations/draft", ["directory": directory], as: Target.self).directory
  }

  func changeAutomation(_ id: String, operation: String) async throws -> Automation {
    var request = request(url("/automations/\(id)/\(operation)"), method: "POST")
    if operation == "run" { request.timeoutInterval = 600 }
    return try await send(request)
  }

  func editAutomation(_ id: String, changes: AutomationChange) async throws -> Automation {
    try await send(request(url("/automations/\(id)"), method: "PATCH", body: JSONEncoder().encode(changes)))
  }
}
