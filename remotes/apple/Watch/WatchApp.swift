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

    func open() {
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    @Sendable func ask(_ what: WatchAsk) async throws -> WatchReply {
        let data = try JSONEncoder().encode(what), s = WCSession.default
        guard s.activationState == .activated else { throw Problem.noPhone }
        let answer: Data = try await withCheckedThrowingContinuation { c in
            s.sendMessageData(data, replyHandler: { c.resume(returning: $0) }, errorHandler: { c.resume(throwing: $0) })
        }
        return try JSONDecoder().decode(WatchReply.self, from: answer)
    }

    func session(_: WCSession, activationDidCompleteWith _: WCSessionActivationState, error _: Error?) {}
}
