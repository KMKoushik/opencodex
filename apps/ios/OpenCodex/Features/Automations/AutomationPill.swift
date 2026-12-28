import SwiftUI

struct AutomationPill: View {
  let model: ChatModel
  let sessionID: String
  @Environment(\.scenePhase) private var phase
  @Environment(\.palette) private var palette
  @State private var jobs: [ChatAutomation] = []

  var body: some View {
    VStack(spacing: 0) {
      if !jobs.isEmpty {
        Menu {
          ForEach(jobs) { job in
            NavigationLink(value: AutomationRoute(id: job.id)) {
              Label("\(job.subtitle) · \(job.name)", systemImage: "clock")
            }
          }
        } label: {
          Label("\(jobs.count) \(jobs.count == 1 ? "automation" : "automations")", systemImage: "clock")
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.color("text-secondary"))
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .glassEffect(.regular.interactive(), in: .capsule)
            .frame(minHeight: 44)
            .contentShape(.capsule)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 14)
      }
    }
    .pollAutomations(
      events: model.events, active: phase == .active,
      scope: [sessionID] + model.permissions.filter { $0.automation != nil }.map(\.id)
    ) {
      do {
        let items: [ChatAutomation] = try await model.client.get("/automations", ["sessionID": sessionID])
        // Refresh the relative times in the native menu even if the schedule is unchanged.
        if !Task.isCancelled, !items.isEmpty || !jobs.isEmpty { jobs = items }
      } catch let error as GatewayError where [404, 422].contains(error.status) {
        return nil
      } catch {
        // A transient failure shouldn't interrupt typing or discard the last known schedules.
      }
      return 30
    }
  }
}
