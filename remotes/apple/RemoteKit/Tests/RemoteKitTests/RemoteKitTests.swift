import XCTest
@testable import RemoteKit

final class WireTests: XCTestCase {
    struct Samples: Decodable {
        struct Message: Decodable {
            let name, path, request, request_signature, answer, answer_signature: String
        }
        let secret, device, nonce, salt, device_key, qr: String
        let messages: [Message]
    }

    func testSharedSamples() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../../protocol/samples.json")
        let s = try JSONDecoder().decode(Samples.self, from: Data(contentsOf: file))
        let secret = try XCTUnwrap(Signing.bytes(hex: s.secret))
        XCTAssertEqual(Signing.deviceKey(secret: secret, device: s.device, nonce: s.nonce, salt: s.salt), s.device_key)
        let key = try XCTUnwrap(Signing.bytes(hex: s.device_key))
        for m in s.messages {
            XCTAssertEqual(Signing.request(key, path: m.path, body: Data(m.request.utf8)), m.request_signature, m.name)
            XCTAssertEqual(Signing.answer(key, to: m.request_signature, body: Data(m.answer.utf8)), m.answer_signature, m.name)
            XCTAssertNotNil(try Answer.read(Data(m.answer.utf8)).status, m.name)
            if m.path.hasSuffix("command") {
                struct E: Decodable { let cmd: RemoteCommand }
                let c = try JSONDecoder().decode(E.self, from: Data(m.request.utf8)).cmd
                XCTAssertEqual(try JSONDecoder().decode(RemoteCommand.self, from: JSONEncoder().encode(c)), c)
            }
        }
        let code = try XCTUnwrap(PairingCode(s.qr))
        XCTAssertEqual([code.host, String(code.port), code.computer], ["192.168.1.20", "8790", "Show Mac"])
        XCTAssertEqual(code.secret, secret)
    }

    func testBadCodesAreRefused() {
        let s = String(repeating: "ab", count: 32)
        XCTAssertNotNil(PairingCode("laserlive://pair?h=10.0.0.2&p=8790&s=\(s)"))
        for bad in ["https://pair?h=10.0.0.2&p=8790&s=\(s)", "laserlive://pair?h=evil.example&p=8790&s=\(s)", "laserlive://pair?h=10.0.0.2/x&p=8790&s=\(s)",
                    "laserlive://pair?h=10.0.0.2&p=0&s=\(s)", "laserlive://pair?h=10.0.0.2&p=8790&s=abcd", "laserlive://other?h=10.0.0.2&p=8790&s=\(s)", "hello"] {
            XCTAssertNil(PairingCode(bad), bad)
        }
    }
}

/// A pretend phone and engine: tests set what it answers and when.
private actor Desk {
    var output = "laser_on"
    var flag = true
    var problem: Problem?
    var delay = Duration.zero
    var deaf = false
    var got: [WatchAsk] = []

    func set(output: String? = nil, flag: Bool? = nil, delay: Duration? = nil, deaf: Bool? = nil) {
        if let output { self.output = output }
        if let flag { self.flag = flag }
        if let delay { self.delay = delay }
        if let deaf { self.deaf = deaf }
    }
    func set(problem: Problem?) { self.problem = problem }

    func ask(_ a: WatchAsk) async throws -> WatchReply {
        got.append(a)
        if !deaf {
            if a.command == .blackout, output == "laser_on" { output = "armed" }
            if a.command == .disarm { output = "disarmed" }
        }
        let body = """
        {"v":1,"run":"r1","seq":0,"ok":true,"code":"ok","text":"ok","pads":[{"id":3,"label":"Tunnel","color":"#35d3ea"}],"status":{"now":\(5000 + got.count),"run":"r1","output":"\(output)",
        "dark":\(output != "laser_on" && !flag),"simulator":false,"cube_connected":true,"cube_output":\(flag),"locked":false,"mode":"show","blind":false,"dimmer":0.4,"effective":0.4,"cue":3,
        "timeline":null,"fault":null,"notice":null,"pads_rev":"p"}}
        """
        let p = problem
        if delay > .zero { try? await Task.sleep(for: delay) }
        return p.map(WatchReply.init(problem:)) ?? WatchReply(body: Data(body.utf8))
    }
}

@MainActor
final class RemoteModelTests: XCTestCase {
    private let desk = Desk()
    private var felt: [Feel] = []
    private lazy var model = RemoteModel(ask: { [desk] in try await desk.ask($0) }, feel: { [unowned self] in felt.append($0) })

    private func until(_ what: String, _ seconds: Double = 4, _ ok: () -> Bool) async {
        let end = Date().addingTimeInterval(seconds)
        while !ok() {
            if Date() > end { return XCTFail("timed out: \(what)") }
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    override func tearDown() async throws { model.rest() }

    func testBlackoutWaitsForTheCubeFlag() async {
        model.wake()
        await until("state") { model.status != nil }
        XCTAssertEqual([model.stateWord, model.headline, model.detail], ["LASER ON", "Tunnel", "Cue 3, level 40%"])
        model.press(.blackout)
        XCTAssertNotNil(model.stop)
        await until("armed") { model.status?.output == "armed" }
        XCTAssertNotNil(model.stop, "the cube still reports output on")
        XCTAssertNotEqual(model.headline, "Laser is off")
        XCTAssertTrue(felt.isEmpty)
        await desk.set(flag: false)
        await until("confirmed", 0.9) { model.stop == nil }
        XCTAssertEqual(model.headline, "Laser is off")
        XCTAssertEqual(felt, [.confirmed])
    }

    func testAnUnconfirmedStopSaysPressTheEStopAndStays() async {
        model.wake()
        await until("state") { model.status != nil }
        await desk.set(problem: .noAnswer)
        let t = ContinuousClock.now
        model.press(.blackout)
        await until("warning") { model.stop?.overdue == true }
        XCTAssertLessThan(ContinuousClock.now - t, .milliseconds(1300))
        XCTAssertNil(model.status, "no last known state")
        XCTAssertEqual(model.stateWord, "NO LINK")
        await until("alarms repeat") { felt.filter { $0 == .alarm }.count >= 2 }
        model.hush()
        XCTAssertEqual(model.stop?.overdue, true, "quiet is not proof")
        await desk.set(flag: false)
        await desk.set(problem: nil)
        await until("a later answer proves it") { model.stop == nil }
    }

    /// An answer asked for before the stop can predate the light.
    func testAnOldAnswerProvesNothing() async {
        await desk.set(output: "armed", flag: false, delay: .milliseconds(600))
        model.wake() // asks now, answered "dark" 600 ms later
        try? await Task.sleep(for: .milliseconds(100))
        await desk.set(output: "laser_on", flag: true, deaf: true)
        model.press(.blackout)
        await until("the warning") { model.stop?.overdue == true }
    }

    func testDisarmIsNotProvedByABlackout() async {
        await desk.set(flag: false, deaf: true)
        model.wake()
        await until("state") { model.status != nil }
        await desk.set(output: "armed")
        model.press(.disarm)
        model.press(.blackout)
        await until("armed is not disarmed") { model.stop?.overdue == true }
        XCTAssertEqual(model.stop?.command, .disarm)
        await desk.set(deaf: false)
        await until("disarmed") { model.stop == nil }
    }

    func testStopsWorkWithNoStateAndNothingElseDoes() async {
        model.press(.cue(3))
        model.press(.go)
        model.turn(to: 1)
        model.press(.blackout)
        await until("sent") { model.status != nil }
        let sent = await desk.got.compactMap(\.command)
        XCTAssertEqual(Set(sent.map(\.isStop)), [true])
    }

    func testLevelIsPacedAndEndsOnTheLastValue() async {
        model.wake()
        await until("state") { model.status != nil }
        let began = ContinuousClock.now
        for i in 0...60 {
            model.turn(to: Double(i) / 100)
            try? await Task.sleep(for: .milliseconds(10))
        }
        let tenths = Int((ContinuousClock.now - began) / .milliseconds(100))
        try? await Task.sleep(for: .milliseconds(300))
        let sent = await desk.got.compactMap { a -> Double? in if case .level(let v)? = a.command { v } else { nil } }
        XCTAssertEqual(sent.last, 0.6)
        XCTAssertLessThanOrEqual(sent.count, tenths + 2)
        XCTAssertGreaterThan(sent.count, 3)
    }

    /// Seen between two simulators: messages held for 20 s, then all at once.
    func testAHeldUpAnswerDoesNotShowAsCurrent() async {
        await desk.set(output: "armed", flag: false, delay: .seconds(3))
        model.wake()
        try? await Task.sleep(for: .milliseconds(3600))
        XCTAssertNil(model.status)
        model.press(.blackout)
        await until("a held up answer still proves the stop", 5) { model.stop == nil }
        XCTAssertNil(model.status)
    }

    func testNoAnswerMeansUnknown() async {
        model.wake()
        await until("state") { model.status != nil }
        await desk.set(delay: .seconds(30))
        await until("unknown again", 5) { model.status == nil }
        XCTAssertEqual(model.headline, "Laser state unknown")
    }
}

/// Against a running engine: `node scripts/with_remote.js swift test …`.
final class RealEngineTests: XCTestCase {
    func testPairAndRunTheShow() async throws {
        guard let qr = ProcessInfo.processInfo.environment["LC_QR"] else { throw XCTSkip("no engine") }
        let code = try XCTUnwrap(PairingCode(qr))
        let client = EngineClient(try await EngineClient.pair(code, name: "Test iPhone"))
        do { _ = try await EngineClient.pair(code, name: "Again"); XCTFail("the code works once") } catch { XCTAssertEqual(error as? Problem, .refused) }

        // A stop first, before any hello, as from a phone that just woke.
        let stop = try Answer.read(await client.send(.blackout, at: 0, run: ""))
        XCTAssertEqual([stop.ok, stop.status?.dark], [true, true])

        let hello = try Answer.read(await client.hello())
        let s = try XCTUnwrap(hello.status), run = s.run
        XCTAssertFalse(try XCTUnwrap(hello.pads).isEmpty)
        XCTAssertTrue(s.simulator)
        let cue = try Answer.read(await client.send(.cue(3), at: s.now, run: run))
        XCTAssertEqual(cue.status?.cue, 3)
        let level = try Answer.read(await client.send(.level(0.25), at: s.now, run: run))
        XCTAssertEqual(level.status?.dimmer ?? 0, 0.25, accuracy: 1e-4)
        let old = try Answer.read(await client.send(.cue(2), at: s.now, run: "before"))
        XCTAssertEqual(old.code, "old_run")
        let down = try Answer.read(await client.send(.disarm, at: 0, run: ""))
        XCTAssertEqual(down.status?.output, "disarmed")
    }

    func testNobodyThere() async throws {
        let p = Pairing(host: "127.0.0.1", port: 9, computer: "x", device: "d", key: String(repeating: "00", count: 32))
        do { _ = try await EngineClient(p).send(.blackout, at: 0, run: ""); XCTFail() } catch { XCTAssertEqual(error as? Problem, .noAnswer) }
    }
}
