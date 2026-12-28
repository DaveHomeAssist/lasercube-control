import SwiftUI
import WidgetKit

/// A button on the watch face. It opens the app and never sends a command.
struct Face: Widget {
    struct Moment: TimelineEntry { let date: Date }
    struct Provider: TimelineProvider {
        func placeholder(in _: Context) -> Moment { Moment(date: .now) }
        func getSnapshot(in _: Context, completion: @escaping (Moment) -> Void) { completion(Moment(date: .now)) }
        func getTimeline(in _: Context, completion: @escaping (WidgetKit.Timeline<Moment>) -> Void) {
            completion(WidgetKit.Timeline(entries: [Moment(date: .now)], policy: .never))
        }
    }

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "open", provider: Provider()) { _ in
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: "laser.burst").font(.title2)
            }
            .containerBackground(.clear, for: .widget)
            .accessibilityLabel("Open Laser Live")
        }
        .configurationDisplayName("Laser Live")
        .description("Opens the remote.")
        .supportedFamilies([.accessoryCircular, .accessoryCorner])
    }
}

@main
struct Faces: WidgetBundle {
    var body: some Widget { Face() }
}
