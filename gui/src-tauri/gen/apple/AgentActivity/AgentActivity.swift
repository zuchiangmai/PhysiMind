// The Live Activity while Agent access is open (health-runtime agent.rs, Indicator): the Dynamic Island and the lock
// screen say access is open or paused, count down to its end, and open the Agent access page when tapped, where it
// closes. Like a hotspot's indicator, it shows wherever the person is.
import ActivityKit
import SwiftUI
import WidgetKit

/// The same type the app starts (PlatformPlugin.swift, AgentAccessAttributes): ActivityKit matches them by name and
/// fields, so both must stay identical.
struct AgentAccessAttributes: ActivityAttributes {
  public struct ContentState: Codable, Hashable {
    var paused: Bool
    var until: Date
    var title: String
    var text: String
    var ended: String
  }
}

private let page = URL(string: "physimind://agents")!
private let brand = Color(red: 10 / 255, green: 115 / 255, blue: 151 / 255)

private struct Mark: View {
  let state: AgentAccessAttributes.ContentState
  var body: some View {
    Image(systemName: state.paused ? "pause.circle.fill" : "dot.radiowaves.left.and.right")
      .foregroundStyle(state.paused ? Color.orange : brand)
  }
}

/// The time left, counted by the system (no update needed); nothing once it is up
private struct Left: View {
  let until: Date
  var body: some View {
    if until > .now {
      Text(timerInterval: Date.now...until, countsDown: true)
        .monospacedDigit()
        .multilineTextAlignment(.trailing)
    }
  }
}

struct AgentAccessLiveActivity: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: AgentAccessAttributes.self) { context in
      // the lock screen and notification banner
      HStack(spacing: 12) {
        Mark(state: context.state).font(.title2)
        VStack(alignment: .leading, spacing: 2) {
          Text(context.isStale ? context.state.ended : context.state.title).font(.headline)
          if !context.isStale {
            Text(context.state.text).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
          }
        }
        Spacer(minLength: 8)
        if !context.isStale {
          Left(until: context.state.until).font(.title3.weight(.semibold)).frame(maxWidth: 80)
        }
      }
      .padding(16)
      .widgetURL(page)
    } dynamicIsland: { context in
      DynamicIsland {
        DynamicIslandExpandedRegion(.leading) {
          Mark(state: context.state).font(.title2)
        }
        DynamicIslandExpandedRegion(.trailing) {
          if !context.isStale {
            Left(until: context.state.until).font(.title3.weight(.semibold)).frame(maxWidth: 80)
          }
        }
        DynamicIslandExpandedRegion(.bottom) {
          VStack(alignment: .leading, spacing: 2) {
            Text(context.isStale ? context.state.ended : context.state.title).font(.headline)
            if !context.isStale {
              Text(context.state.text).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
        }
      } compactLeading: {
        Mark(state: context.state)
      } compactTrailing: {
        if !context.isStale {
          Left(until: context.state.until).frame(maxWidth: 44)
        }
      } minimal: {
        Mark(state: context.state)
      }
      .widgetURL(page)
    }
  }
}

@main
struct AgentActivityBundle: WidgetBundle {
  var body: some Widget {
    AgentAccessLiveActivity()
  }
}
