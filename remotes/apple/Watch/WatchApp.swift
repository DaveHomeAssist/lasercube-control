import os
import RemoteKit
import SwiftUI
import WatchConnectivity
import WatchKit

@main
struct WatchApp: App {
    @StateObject private var model = RemoteModel(ask: PhoneLink.shared.ask, feel: { feel in
        WKInterfaceDevice.current().play(feel == .confirmed ? .success : feel == .refused ? .failure : .notification)
    })

    init() { PhoneLink.shared.open() }

    var body: some Scene { WindowGroup { RootView(model: model) } }
}

/// One message to the iPhone and its answer. A message from the open watch app
/// starts the iPhone app in the background when it is not running.
final class PhoneLink: NSObject, WCSessionDelegate {
    static let shared = PhoneLink()
    private let log = Logger(subsystem: "com.systembydave.laserlive", category: "link")

    func open() {
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    @Sendable func ask(_ what: WatchAsk) async throws -> WatchReply {
        let data = try JSONEncoder().encode(what), s = WCSession.default
        guard s.activationState == .activated else {
            log.error("not activated yet")
            throw Problem.noPhone
        }
        let answer: Data = try await withCheckedThrowingContinuation { c in
            s.sendMessageData(data, replyHandler: { c.resume(returning: $0) }, errorHandler: { [log] e in
                log.error("\(e.localizedDescription, privacy: .public), reachable \(s.isReachable)")
                c.resume(throwing: e)
            })
        }
        return try JSONDecoder().decode(WatchReply.self, from: answer)
    }

    func session(_: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: Error?) {
        log.notice("activated \(state.rawValue), \(error?.localizedDescription ?? "no error", privacy: .public)")
    }
}
