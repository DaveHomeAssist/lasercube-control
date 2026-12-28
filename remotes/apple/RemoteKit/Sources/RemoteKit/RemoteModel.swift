import Foundation

public enum Feel: Sendable { case confirmed, refused, alarm }

/// What the watch shows and does, without any watch code, so it is tested on
/// a Mac. `ask` hands one message to the phone.
@MainActor
public final class RemoteModel: ObservableObject {
    public struct Stop: Equatable {
        public var command: RemoteCommand
        /// An answer proves the stop only if it was asked for with or after it.
        var order: Int
        public var overdue = false
        public var quiet = false
    }

    public struct Note: Equatable {
        public let text: String
        let id: Int
    }

    /// nil means unknown. The last known state is never shown as current.
    @Published public private(set) var status: Status?
    @Published public private(set) var problem: Problem?
    @Published public private(set) var pads: [Pad] = []
    @Published public private(set) var stop: Stop?
    @Published public private(set) var note: Note?
    /// While the crown is being turned, what the wrist asked for.
    @Published public private(set) var wanted: Double?

    public static let overdueAfter = Duration.seconds(1)
    static let fresh = Duration.milliseconds(2500)
    static let resendFor = Duration.seconds(10)

    private let ask: @Sendable (WatchAsk) async throws -> WatchReply
    private let feel: (Feel) -> Void
    // Keeps counting while the watch sleeps.
    private let clock = ContinuousClock()
    private let start = ContinuousClock.now

    private var order = 0
    private var shown = 0
    private var heard: ContinuousClock.Instant?
    private var ahead: Int?
    private var run = ""
    private var padsRev = ""
    private var polling: Task<Void, Never>?
    private var openPolls: [Int: ContinuousClock.Instant] = [:]
    private var levels: Task<Void, Never>?
    private var notes = 0

    public init(ask: @escaping @Sendable (WatchAsk) async throws -> WatchReply, feel: @escaping (Feel) -> Void = { _ in }) {
        self.ask = ask
        self.feel = feel
    }

    // MARK: Words

    public var stateWord: String {
        guard let s = status else { return problem == nil ? "CONNECTING" : "NO LINK" }
        if s.laserOn { return "LASER ON" }
        if !s.dark { return "NOT DARK" }
        return s.output == "armed" ? "ARMED, DARK" : "DISARMED"
    }

    public var headline: String {
        guard let s = status else { return "Laser state unknown" }
        if !s.laserOn { return s.dark ? "Laser is off" : "Laser may be on" }
        return pads.first { $0.id == s.cue }?.label ?? "Laser on"
    }

    public var detail: String {
        guard let s = status else { return problem?.text ?? "Asking your iPhone" }
        if let f = s.fault { return f }
        if !s.live { return "Forge. Blackout and Disarm only" }
        if s.laserOn { return (s.cue.map { "Cue \($0), level " } ?? "Level ") + percent(s.dimmer) }
        if s.simulator { return "Simulator" }
        if !s.cubeConnected { return "No cube connected" }
        return s.dark ? "The cube reports output off" : "The cube still reports output on"
    }

    public func percent(_ v: Double) -> String { "\(Int((v * 100).rounded()))%" }

    /// Cues, GO and level. Stops work whatever this says.
    public var canRun: Bool { status?.live == true && ahead != nil }

    // MARK: Asking

    /// Once a second while the screen is on, and never otherwise.
    public func wake() {
        guard polling == nil else { return }
        heard = clock.now // the first answer gets as long as any other
        polling = Task { [weak self] in
            while !Task.isCancelled {
                self?.poll()
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    public func rest() {
        polling?.cancel()
        polling = nil
        if stop == nil { forget() }
    }

    private func forget() {
        status = nil
        problem = nil
        heard = nil
    }

    private func poll() {
        if let h = heard, clock.now - h > Self.fresh { status = nil; problem = problem ?? .noPhone }
        // Unanswered questions must not pile up, but a lost one is given up on.
        openPolls = openPolls.filter { clock.now - $0.value < .seconds(5) }
        guard openPolls.count < 2 else { return }
        let mine = next()
        openPolls[mine] = clock.now
        let what = WatchAsk(pads.isEmpty || run.isEmpty || padsRev != status?.padsRev ? .hello : .status)
        Task {
            await take(what, mine)
            openPolls[mine] = nil
        }
    }

    private func next() -> Int {
        order += 1
        return order
    }

    @discardableResult
    private func take(_ what: WatchAsk, _ mine: Int) async -> Answer? {
        let asked = clock.now
        let reply = (try? await ask(what)) ?? WatchReply(problem: .noPhone)
        guard let body = reply.body, let a = try? Answer.read(body), let s = a.status else {
            if mine > shown {
                status = nil
                problem = reply.problem ?? .noAnswer
            }
            return nil
        }
        if let p = a.pads { pads = p; padsRev = s.padsRev }
        // An answer that was held up on the way, or overtaken by a newer one, says
        // nothing about now. It can still prove a stop below.
        if mine > shown, clock.now - asked < Self.fresh {
            shown = mine
            if s.run != run { padsRev = a.pads == nil ? "" : padsRev }
            run = s.run
            status = s
            problem = nil
            heard = clock.now
            ahead = s.now - uptime
        }
        if let st = stop, mine >= st.order, s.dark, st.command == .blackout || s.output == "disarmed" {
            stop = nil
            feel(.confirmed)
        }
        return a
    }

    private var uptime: Int {
        let d = (clock.now - start).components
        return Int(d.seconds) * 1000 + Int(d.attoseconds / 1_000_000_000_000_000)
    }

    // MARK: Doing

    public func press(_ c: RemoteCommand) {
        if c.isStop { halt(c); return }
        guard canRun, let ahead else { return }
        let what = WatchAsk(.command, command: c, at: max(0, uptime + ahead), run: run), mine = next()
        Task {
            let a = await take(what, mine)
            if a?.ok == true { feel(.confirmed) } else { refuse(a?.text ?? problem?.text ?? Problem.noAnswer.text) }
        }
    }

    private func refuse(_ text: String) {
        feel(.refused)
        notes += 1
        let id = notes
        note = Note(text: text, id: id)
        Task {
            try? await Task.sleep(for: .seconds(3))
            if note?.id == id { note = nil }
        }
    }

    private func halt(_ c: RemoteCommand) {
        levels?.cancel()
        levels = nil
        wanted = nil
        let mine = next()
        // A Disarm still waiting is the stronger stop, so it keeps its place.
        let keep = stop?.command == .disarm ? .disarm : c
        stop = Stop(command: keep, order: mine)
        Task {
            let began = clock.now
            var n = mine
            while stop?.order == mine, clock.now - began < Self.resendFor {
                let order = n
                Task { await take(WatchAsk(.command, command: keep), order) }
                try? await Task.sleep(for: .milliseconds(500))
                n = next()
            }
        }
        Task {
            try? await Task.sleep(for: Self.overdueAfter)
            while stop?.order == mine {
                stop?.overdue = true
                if stop?.quiet == false { feel(.alarm) }
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    /// The person pressed the E-stop and wants the tapping to end. The warning
    /// itself stays until an answer proves the stop.
    public func hush() { stop?.quiet = true }

    /// At most ten a second, and always the last one.
    public func turn(to v: Double) {
        guard canRun, stop == nil else { return }
        wanted = min(1, max(0, v))
        guard levels == nil else { return }
        levels = Task { [weak self] in
            var sent: Double?
            while !Task.isCancelled, let self, let w = self.wanted, w != sent, let ahead = self.ahead {
                sent = w
                let what = WatchAsk(.command, command: .level(w), at: max(0, self.uptime + ahead), run: self.run), mine = self.next()
                Task {
                    let a = await self.take(what, mine)
                    if a?.ok != true, a?.code != "repeat" { self.refuse(a?.text ?? Problem.noAnswer.text) }
                }
                try? await Task.sleep(for: .milliseconds(100))
            }
            if !Task.isCancelled { self?.levels = nil }
        }
    }

    /// The crown went back to sleep: show the engine's own number again.
    public func settle() { if levels == nil { wanted = nil } }
}
