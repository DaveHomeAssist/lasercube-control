import Foundation

public enum Problem: String, Codable, Error, Sendable {
    /// The phone has no computer yet.
    case notPaired
    /// Laser Live did not answer the phone.
    case noAnswer
    /// Laser Live does not know this phone (any more).
    case refused
    /// Something answered, but not the paired computer.
    case notGenuine
    /// The watch can't reach the phone.
    case noPhone

    public var text: String {
        switch self {
        case .notPaired: "Open Laser Live on your iPhone and pair it"
        case .noAnswer: "Laser Live is not answering"
        case .refused: "Not paired any more. Pair again on your iPhone"
        case .notGenuine: "Another device answered. Check the address"
        case .noPhone: "Your iPhone is not in reach"
        }
    }
}

/// Talks to the engine's listener. Runs on the phone.
public actor EngineClient {
    public private(set) var pairing: Pairing
    private var run: String?
    private var seq = 0
    private let session: URLSession

    static func makeSession() -> URLSession {
        let c = URLSessionConfiguration.ephemeral
        c.timeoutIntervalForRequest = 2
        c.timeoutIntervalForResource = 3
        c.waitsForConnectivity = false
        // A stop must not queue behind other requests.
        c.httpMaximumConnectionsPerHost = 12
        return URLSession(configuration: c)
    }

    public init(_ pairing: Pairing) {
        self.pairing = pairing
        session = Self.makeSession()
    }

    /// Trade the QR code's one-time secret for a device key.
    public static func pair(_ code: PairingCode, name: String) async throws -> Pairing {
        struct Ask: Encodable { let v = 1; let name: String; let nonce: String }
        let nonce = newNonce()
        let body = try JSONEncoder().encode(Ask(name: name, nonce: nonce))
        let session = makeSession()
        defer { session.finishTasksAndInvalidate() }
        let data = try await post(session, code.host, code.port, "pair", code.secret, body)
        guard let a = try? Answer.read(data), let device = a.device, let salt = a.salt else { throw Problem.notGenuine }
        let key = Signing.deviceKey(secret: code.secret, device: device, nonce: nonce, salt: salt)
        return Pairing(host: code.host, port: code.port, computer: a.computer ?? code.computer, device: device, key: key)
    }

    /// Current state, with the pads and this run's name.
    public func hello() async throws -> Data {
        let data = try await ask("hello", Envelope(device: pairing.device))
        if let a = try? Answer.read(data), let r = a.run {
            // Never step back: a command may be on its way with a later number.
            seq = r == run ? max(seq, a.seq ?? 0) : a.seq ?? 0
            run = r
        }
        return data
    }

    public func status() async throws -> Data {
        try await ask("status", Envelope(device: pairing.device))
    }

    /// `at` and `run` are when the watch was tapped, on the engine's clock.
    public func send(_ cmd: RemoteCommand, at: Int, run tapped: String) async throws -> Data {
        if cmd.isStop { return try await stop(cmd) }
        if run == nil { _ = try await hello() }
        seq += 1
        let data = try await ask("command", Envelope(device: pairing.device, run: tapped, seq: seq, at: at, cmd: cmd))
        if (try? Answer.read(data))?.code == "old_run" { run = nil }
        return data
    }

    /// Send a stop again every 300 ms until one is answered. It needs no hello
    /// first: the engine takes a stop whatever its number, age or run.
    private func stop(_ cmd: RemoteCommand, tries: Int = 8) async throws -> Data {
        seq += 1
        let e = Envelope(device: pairing.device, run: run ?? "", seq: seq, at: 0, cmd: cmd)
        return try await withThrowingTaskGroup(of: Result<Data, Error>.self) { group in
            for i in 0..<tries {
                group.addTask {
                    do {
                        try await Task.sleep(for: .milliseconds(300 * i))
                        return .success(try await self.ask("command", e))
                    } catch { return .failure(error) }
                }
            }
            var last: Error = Problem.noAnswer
            for try await r in group {
                switch r {
                case .success(let d):
                    group.cancelAll()
                    return d
                case .failure(let error): last = error
                }
            }
            throw last
        }
    }

    // MARK: Requests

    struct Envelope: Encodable {
        var v = 1
        var device: String
        var nonce = ""
        var run: String?
        var seq: Int?
        var at: Int?
        var cmd: RemoteCommand?

        init(device: String, run: String? = nil, seq: Int? = nil, at: Int? = nil, cmd: RemoteCommand? = nil) {
            self.device = device
            self.run = run
            self.seq = seq
            self.at = at
            self.cmd = cmd
        }
    }

    private func ask(_ what: String, _ envelope: Envelope) async throws -> Data {
        guard let key = Signing.bytes(hex: pairing.key) else { throw Problem.notPaired }
        var e = envelope
        e.nonce = Self.newNonce() // fresh for every try, so an old answer never fits
        return try await Self.post(session, pairing.host, pairing.port, what, key, try JSONEncoder().encode(e))
    }

    static func newNonce() -> String {
        Signing.hex((0..<8).map { _ in UInt8.random(in: .min ... .max) }) // the system's secure generator
    }

    private static func post(_ session: URLSession, _ host: String, _ port: Int, _ what: String, _ key: Data, _ body: Data) async throws -> Data {
        let path = "/remote/v1/\(what)"
        guard let url = URL(string: "http://\(host):\(port)\(path)") else { throw Problem.notPaired }
        let sig = Signing.request(key, path: path, body: body)
        var r = URLRequest(url: url)
        r.httpMethod = "POST"
        r.httpBody = body
        r.networkServiceType = .responsiveData
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.setValue(sig, forHTTPHeaderField: "X-Laser-Signature")
        guard let (data, response) = try? await session.data(for: r), let http = response as? HTTPURLResponse else { throw Problem.noAnswer }
        if http.statusCode == 401 { throw Problem.refused }
        guard http.statusCode == 200, http.value(forHTTPHeaderField: "X-Laser-Signature") == Signing.answer(key, to: sig, body: data) else { throw Problem.notGenuine }
        return data
    }
}

// MARK: - Watch to phone

/// What the watch asks the phone.
public struct WatchAsk: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable { case hello, status, command }
    public var kind: Kind
    public var command: RemoteCommand?
    public var at: Int
    public var run: String

    public init(_ kind: Kind, command: RemoteCommand? = nil, at: Int = 0, run: String = "") {
        self.kind = kind
        self.command = command
        self.at = at
        self.run = run
    }
}

/// The engine's own answer, already checked by the phone, or what went wrong.
public struct WatchReply: Codable, Equatable, Sendable {
    public var body: Data?
    public var problem: Problem?

    public init(body: Data) { self.body = body }
    public init(problem: Problem) { self.problem = problem }
}

extension EngineClient {
    public func relay(_ ask: WatchAsk) async -> WatchReply {
        do {
            switch ask.kind {
            case .hello: return WatchReply(body: try await hello())
            case .status: return WatchReply(body: try await status())
            case .command:
                guard let c = ask.command else { return WatchReply(problem: .noAnswer) }
                return WatchReply(body: try await send(c, at: ask.at, run: ask.run))
            }
        } catch {
            return WatchReply(problem: error as? Problem ?? .noAnswer)
        }
    }
}
