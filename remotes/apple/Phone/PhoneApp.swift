import os
import RemoteKit
import SwiftUI
import UIKit
import WatchConnectivity

@main
struct PhoneApp: App {
    @UIApplicationDelegateAdaptor(Delegate.self) private var delegate
    @AppStorage("look") private var look = Look.system

    var body: some Scene {
        WindowGroup {
            HomeView(hub: Hub.shared, look: $look).preferredColorScheme(look.scheme)
        }
    }

    final class Delegate: NSObject, UIApplicationDelegate {
        /// The watch can start this app in the background, with no screen, so
        /// the link to it opens here and not in a view.
        func application(_: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
            Hub.shared.openWatchLink()
            return true
        }
    }
}

enum Look: String, CaseIterable, Identifiable {
    case system, light, dark
    var id: Self { self }
    var scheme: ColorScheme? { self == .system ? nil : self == .light ? .light : .dark }
    var name: String { self == .system ? "Auto" : rawValue.capitalized }
}

/// The phone's side: one paired computer, and the watch's messages passed on.
@MainActor
final class Hub: NSObject, ObservableObject {
    static let shared = Hub()
    private let log = Logger(subsystem: "com.systembydave.laserlive", category: "link")

    @Published private(set) var pairing: Pairing?
    @Published private(set) var status: Status?
    @Published private(set) var problem: Problem?
    @Published private(set) var working = false
    @Published var message: String?
    @Published private(set) var watchReady = false

    private var client: EngineClient?

    override private init() {
        super.init()
        use(PairingStore.load())
        #if DEBUG
        // The simulator has no camera: `-pair laserlive://…` stands in for it.
        if let i = CommandLine.arguments.firstIndex(of: "-pair"), i + 1 < CommandLine.arguments.count, let c = PairingCode(CommandLine.arguments[i + 1]) {
            Task { await pair(c) }
        }
        #endif
    }

    private func use(_ p: Pairing?) {
        pairing = p
        client = p.map(EngineClient.init)
        status = nil
        problem = nil
    }

    func pair(_ code: PairingCode) async {
        working = true
        defer { working = false }
        do {
            let p = try await EngineClient.pair(code, name: UIDevice.current.name)
            guard PairingStore.save(p) else { message = "The iPhone could not store the pairing. Try again."; return }
            use(p)
            await check()
        } catch Problem.refused {
            message = "That code is used up or too old. Choose Add a watch again on the computer."
        } catch {
            message = "No answer from \(code.computer). Allow Local Network for Laser Live in Settings, and check that both are on the same network."
        }
    }

    func forget() {
        _ = PairingStore.save(nil)
        use(nil)
    }

    func move(to host: String) {
        guard var p = pairing, Pairing.isAddress(host) else { message = "Type an address such as 192.168.1.20."; return }
        p.host = host
        guard PairingStore.save(p) else { message = "The iPhone could not store the address. Try again."; return }
        use(p)
        Task { await check() }
    }

    func check() async {
        guard let client else { return }
        let r = await client.relay(WatchAsk(.status))
        guard client === self.client else { return } // forgotten or moved meanwhile
        status = r.body.flatMap { try? Answer.read($0) }?.status
        problem = status == nil ? r.problem ?? .noAnswer : nil
    }

    fileprivate func answer(_ data: Data) async -> Data {
        watchReady = true
        // Keep iOS from pausing the app between the watch's tap and the engine's answer.
        let hold = UIApplication.shared.beginBackgroundTask(withName: "watch")
        defer { UIApplication.shared.endBackgroundTask(hold) }
        let reply: WatchReply
        if let ask = try? JSONDecoder().decode(WatchAsk.self, from: data) {
            reply = await client?.relay(ask) ?? WatchReply(problem: .notPaired)
        } else {
            reply = WatchReply(problem: .noAnswer)
        }
        log.info("answered the watch: \(reply.problem?.rawValue ?? "ok", privacy: .public)")
        return (try? JSONEncoder().encode(reply)) ?? Data()
    }
}

extension Hub: WCSessionDelegate {
    func openWatchLink() {
        guard WCSession.isSupported() else { return }
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    private nonisolated func note(_ s: WCSession) {
        let ready = s.activationState == .activated && s.isPaired && s.isWatchAppInstalled
        Task { @MainActor in self.watchReady = ready }
    }

    nonisolated func session(_ s: WCSession, activationDidCompleteWith _: WCSessionActivationState, error _: Error?) { note(s) }
    nonisolated func sessionWatchStateDidChange(_ s: WCSession) { note(s) }
    nonisolated func sessionDidBecomeInactive(_: WCSession) {}
    nonisolated func sessionDidDeactivate(_ s: WCSession) { s.activate() } // the person changed watches
    nonisolated func session(_: WCSession, didReceiveMessageData data: Data, replyHandler: @escaping (Data) -> Void) {
        Task { replyHandler(await self.answer(data)) }
    }
}
