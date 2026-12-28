import RemoteKit
import SwiftUI

enum Tone {
    static let on = Color(red: 1, green: 0.48, blue: 0.89)
    static let armed = Color(red: 1, green: 0.72, blue: 0.3)
    static let quiet = Color(red: 0.66, green: 0.69, blue: 0.73)
    static let key = LinearGradient(colors: [Color(white: 0.16), Color(white: 0.08)], startPoint: .top, endPoint: .bottom)
    static let red = LinearGradient(colors: [Color(red: 0.85, green: 0.21, blue: 0.18), Color(red: 0.65, green: 0.11, blue: 0.08)], startPoint: .top, endPoint: .bottom)
}

struct RootView: View {
    @ObservedObject var model: RemoteModel
    @Environment(\.scenePhase) private var phase
    @Environment(\.isLuminanceReduced) private var dimmed
    @State private var page = 0

    var body: some View {
        ZStack {
            if model.stop?.overdue == true {
                AlarmView(model: model)
            } else if dimmed {
                // Nothing is asked while the wrist is down, so nothing is claimed.
                Text("Raise your wrist to see the laser state").multilineTextAlignment(.center).foregroundStyle(Tone.quiet)
            } else {
                GeometryReader { g in
                    VStack(spacing: 2) {
                        // Beside the clock, which the system draws at the right.
                        top.frame(height: g.safeAreaInsets.top)
                        TabView(selection: $page) {
                            MainPage(model: model, shown: page == 0).tag(0)
                            CuesPage(model: model, shown: page == 1).tag(1)
                            LevelPage(model: model, shown: page == 2).tag(2)
                        }
                        .tabViewStyle(.page(indexDisplayMode: .never))
                    }
                    .ignoresSafeArea()
                }
            }
        }
        .onChange(of: phase, initial: true) { _, now in if now == .active { model.wake() } else { model.rest() } }
        #if DEBUG
        // For screenshots in the simulator: `-tour` pages through once there is a link,
        // `-press blackout` presses it.
        .task {
            let a = CommandLine.arguments
            if a.contains("-tour") {
                while model.status == nil { try? await Task.sleep(for: .milliseconds(500)) }
                for p in [1, 2, 0] {
                    page = p
                    try? await Task.sleep(for: .seconds(14))
                }
            }
            if a.contains("-press") {
                for _ in 0..<40 where model.status == nil { try? await Task.sleep(for: .milliseconds(500)) }
                try? await Task.sleep(for: .seconds(1))
                model.press(.blackout)
            }
        }
        #endif
    }

    private var top: some View {
        HStack {
            Text(model.stop != nil ? "SENDING" : model.stateWord)
                .foregroundStyle(model.status?.laserOn == true ? Tone.on : model.status == nil || model.status?.dark == false || model.status?.output == "armed" ? Tone.armed : .white)
                .font(.footnote.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.6)
            Spacer(minLength: 0)
        }
        .padding(.leading, 20).padding(.trailing, 66)
        .accessibilityLabel("State: \(model.stateWord)")
    }
}

/// On every page, and what a double tap does on watches that have it.
struct BlackoutButton: View {
    @ObservedObject var model: RemoteModel
    var tall = false
    let shown: Bool

    var body: some View {
        Button { model.press(.blackout) } label: {
            Text(model.stop != nil ? "Sending" : "Blackout").font(tall ? .title3.bold() : .body.bold()).foregroundStyle(.white)
                .frame(maxWidth: .infinity, minHeight: 44, maxHeight: tall ? .infinity : 46)
                .background(Tone.red, in: RoundedRectangle(cornerRadius: 20))
                .overlay(RoundedRectangle(cornerRadius: 20).stroke(.white.opacity(0.3)))
        }
        .buttonStyle(.plain)
        .handGestureShortcut(.primaryAction, isEnabled: shown)
        .accessibilityLabel("Blackout")
        .accessibilityHint("Turns the laser off. It stays armed")
    }
}

struct Key: View {
    let title: String
    let act: () -> Void
    var body: some View {
        Button(action: act) {
            Text(title).font(.footnote.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 44)
                .background(Tone.key, in: RoundedRectangle(cornerRadius: 14))
                .overlay(RoundedRectangle(cornerRadius: 14).stroke(.white.opacity(0.18)))
        }
        .buttonStyle(.plain)
    }
}

struct MainPage: View {
    @ObservedObject var model: RemoteModel
    let shown: Bool

    var body: some View {
        VStack(spacing: 5) {
            VStack(alignment: .leading, spacing: 1) {
                Text(model.headline).font(.headline).lineLimit(1).minimumScaleFactor(0.8)
                Text(model.note?.text ?? model.detail).font(.caption2).foregroundStyle(model.note == nil ? Tone.quiet : Tone.armed)
                    .lineLimit(2).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10).padding(.top, 4).layoutPriority(1)
            .accessibilityElement(children: .combine)
            BlackoutButton(model: model, tall: true, shown: shown)
            HStack(spacing: 6) {
                Key(title: "Disarm") { model.press(.disarm) }.accessibilityHint("Full stop. The console must arm again")
                if let t = model.status?.timeline {
                    Key(title: "GO") { model.press(.go) }.disabled(!model.canRun || t.blocked != nil)
                        .accessibilityLabel(t.next.map { "GO, next \($0)" } ?? "GO")
                }
            }
        }
        .edges()
    }
}

extension View {
    /// Room for the round corners of the display.
    func edges() -> some View { padding(.horizontal, 7).padding(.bottom, 9).ignoresSafeArea(edges: .bottom) }
}

struct CuesPage: View {
    @ObservedObject var model: RemoteModel
    let shown: Bool

    var body: some View {
        VStack(spacing: 5) {
            grid
            BlackoutButton(model: model, shown: shown)
        }
        .edges()
    }

    @ViewBuilder private var grid: some View {
        if model.canRun {
            ScrollView {
                LazyVGrid(columns: [GridItem(spacing: 6), GridItem()], spacing: 6) { ForEach(model.pads) { pad($0) } }.padding(2)
            }
            .overlay(alignment: .bottom) { NoteBar(model: model) }
        } else {
            Unavailable(model: model)
        }
    }

    private func pad(_ p: Pad) -> some View {
        let on = model.status?.cue == p.id
        return Button { model.press(.cue(p.id)) } label: {
            VStack(alignment: .leading, spacing: 0) {
                Text("\(p.id)\(on ? ", on" : "")").font(.caption2).foregroundStyle(Tone.quiet)
                Text(p.label).font(.footnote.weight(.semibold)).lineLimit(1)
            }
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading).padding(.leading, 9)
            .background(Tone.key)
            .overlay(alignment: .leading) { Color(hex: p.color).frame(width: 3) }
            .clipShape(RoundedRectangle(cornerRadius: 11))
            .overlay(RoundedRectangle(cornerRadius: 11).stroke(on ? Tone.on : .white.opacity(0.18), lineWidth: on ? 2 : 1))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Cue \(p.id), \(p.label)").accessibilityAddTraits(on ? .isSelected : [])
    }
}

struct LevelPage: View {
    @ObservedObject var model: RemoteModel
    let shown: Bool
    @State private var awake = false
    @State private var turned = 0.0
    @State private var sleep: Task<Void, Never>?
    @FocusState private var focus: Bool

    var body: some View {
        VStack(spacing: 5) {
            dial
            BlackoutButton(model: model, shown: shown)
        }
        .edges()
    }

    @ViewBuilder private var dial: some View {
        if model.canRun, let s = model.status {
            let level = model.wanted ?? s.dimmer
            ring(level)
                .overlay {
                    VStack(spacing: 0) {
                        Text(model.percent(level)).font(.title2.bold().monospacedDigit())
                        // DMX, MIDI or audio can hold the output lower.
                        Text(s.effective < s.dimmer - 0.005 ? "Out \(model.percent(level * s.effective / max(s.dimmer, 0.001)))" : awake ? "Crown on" : "Tap to turn")
                            .font(.caption2).foregroundStyle(awake ? Tone.on : Tone.quiet)
                    }
                }
                .contentShape(Rectangle())
                .onTapGesture { wake(s.dimmer) }
                .focusable(awake).focused($focus)
                .digitalCrownRotation($turned, from: 0, through: 100, by: 1, sensitivity: .medium, isContinuous: false, isHapticFeedbackEnabled: true)
                .onChange(of: turned) { _, v in
                    guard awake, abs(v / 100 - (model.wanted ?? s.dimmer)) >= 0.005 else { return }
                    model.turn(to: (v.rounded()) / 100)
                    stayAwake()
                }
                .onChange(of: shown) { _, now in if !now { doze() } }
                .overlay(alignment: .bottom) { NoteBar(model: model) }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Level").accessibilityValue(model.percent(level))
                .accessibilityAdjustableAction { d in
                    model.turn(to: level + (d == .increment ? 0.05 : -0.05))
                    stayAwake()
                }
        } else {
            Unavailable(model: model)
        }
    }

    private func ring(_ v: Double) -> some View {
        ZStack {
            Circle().trim(from: 0, to: 0.75).stroke(Color(white: 0.16), style: StrokeStyle(lineWidth: 8, lineCap: .round))
            Circle().trim(from: 0, to: 0.75 * v).stroke(awake ? Tone.on : Tone.quiet, style: StrokeStyle(lineWidth: 8, lineCap: .round))
        }
        .rotationEffect(.degrees(135)).padding(6)
    }

    /// The crown does nothing until the ring is tapped, so a sleeve can't raise the light.
    private func wake(_ now: Double) {
        turned = (now * 100).rounded()
        awake = true
        focus = true
        stayAwake()
    }

    private func stayAwake() {
        sleep?.cancel()
        sleep = Task {
            try? await Task.sleep(for: .seconds(5))
            if !Task.isCancelled { doze() }
        }
    }

    private func doze() {
        sleep?.cancel()
        awake = false
        focus = false
        model.settle()
    }
}

struct NoteBar: View {
    @ObservedObject var model: RemoteModel
    var body: some View {
        if let n = model.note {
            Text(n.text).font(.caption2).padding(6).frame(maxWidth: .infinity).background(.black.opacity(0.85), in: RoundedRectangle(cornerRadius: 8)).foregroundStyle(Tone.armed)
        }
    }
}

struct Unavailable: View {
    @ObservedObject var model: RemoteModel
    var body: some View {
        Text(model.status == nil ? model.detail : "Not in Forge").font(.footnote).multilineTextAlignment(.center).foregroundStyle(Tone.quiet)
            .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 6)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// A stop nobody confirmed. It stays until an answer proves the stop.
struct AlarmView: View {
    @ObservedObject var model: RemoteModel
    var body: some View {
        VStack(spacing: 7) {
            Text("Press the E\u{2011}stop").font(.title3.bold()).multilineTextAlignment(.center)
            Text("\(model.stop?.command == .disarm ? "Disarm" : "Blackout") was not confirmed. The laser may still be on.").font(.footnote).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            Button { model.press(model.stop?.command ?? .blackout) } label: {
                Text("Send again").font(.body.bold()).foregroundStyle(Color(red: 0.55, green: 0.07, blue: 0.05)).frame(maxWidth: .infinity, minHeight: 44)
                    .background(.white, in: RoundedRectangle(cornerRadius: 14))
            }
            .buttonStyle(.plain).handGestureShortcut(.primaryAction)
            if model.stop?.quiet == false {
                Button("Stop tapping my wrist") { model.hush() }.buttonStyle(.plain).font(.caption2).frame(minHeight: 44)
            }
        }
        .padding(.horizontal, 8).frame(maxWidth: .infinity, maxHeight: .infinity)
        .ignoresSafeArea(edges: .bottom)
        .background(Color(red: 0.69, green: 0.11, blue: 0.09).ignoresSafeArea())
    }
}

extension Color {
    /// `#rrggbb`, or gray for anything else.
    init(hex: String) {
        guard hex.count == 7, hex.hasPrefix("#"), let v = Int(hex.dropFirst(), radix: 16) else { self = .gray; return }
        self.init(red: Double(v >> 16 & 255) / 255, green: Double(v >> 8 & 255) / 255, blue: Double(v & 255) / 255)
    }
}
