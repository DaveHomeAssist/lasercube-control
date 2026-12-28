import CryptoKit
import Foundation

// The protocol of docs/specs/watch-remote-v1.md, section 7. The signed samples
// in remotes/protocol hold this file and src/remote.rs to the same bytes.

/// Everything a watch can ask for. There is no command to arm or turn on.
public enum RemoteCommand: Equatable, Codable, Sendable {
    case blackout, disarm, go
    case cue(Int)
    case level(Double)

    public var isStop: Bool { self == .blackout || self == .disarm }

    private enum Keys: String, CodingKey { case type, id, value }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "blackout": self = .blackout
        case "disarm": self = .disarm
        case "go": self = .go
        case "cue": self = .cue(try c.decode(Int.self, forKey: .id))
        case "level": self = .level(try c.decode(Double.self, forKey: .value))
        case let other: throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "Unknown command \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .blackout: try c.encode("blackout", forKey: .type)
        case .disarm: try c.encode("disarm", forKey: .type)
        case .go: try c.encode("go", forKey: .type)
        case .cue(let id):
            try c.encode("cue", forKey: .type)
            try c.encode(id, forKey: .id)
        case .level(let v):
            try c.encode("level", forKey: .type)
            try c.encode(v, forKey: .value)
        }
    }
}

public struct Pad: Codable, Equatable, Identifiable, Sendable {
    public let id: Int
    public let label: String
    /// `#rrggbb`
    public let color: String
}

public struct Status: Decodable, Equatable, Sendable {
    public struct Timeline: Decodable, Equatable, Sendable {
        public let state: String
        public let positionMs: Int
        public let lengthMs: Int
        public let next: String?
        public let blocked: String?
    }

    /// Engine clock in ms.
    public let now: Int
    public let run: String
    /// `disarmed`, `armed` or `laser_on`.
    public let output: String
    /// Not lit as far as software can tell. Not a measurement of light.
    public let dark: Bool
    public let simulator: Bool
    public let cubeConnected: Bool
    public let cubeOutput: Bool?
    public let locked: Bool
    /// `show` or `burn`.
    public let mode: String
    public let blind: Bool
    public let dimmer: Double
    public let effective: Double
    public let cue: Int?
    public let timeline: Timeline?
    public let fault: String?
    public let notice: String?
    public let padsRev: String

    public var laserOn: Bool { output == "laser_on" }
    public var live: Bool { mode == "show" }
}

/// Any signed answer; which fields are there depends on the request.
public struct Answer: Decodable, Equatable, Sendable {
    public let run: String?
    public let seq: Int?
    public let computer: String?
    public let pads: [Pad]?
    public let ok: Bool?
    public let code: String?
    public let text: String?
    public let status: Status?
    // pairing
    public let device: String?
    public let salt: String?

    public static func read(_ data: Data) throws -> Answer {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return try d.decode(Answer.self, from: data)
    }
}

// MARK: - Signing

public enum Signing {
    public static func hex<B: Sequence>(_ bytes: B) -> String where B.Element == UInt8 {
        bytes.map { String(format: "%02x", $0) }.joined()
    }

    public static func bytes(hex: String) -> Data? {
        let digits = Array(hex.utf8)
        guard digits.count.isMultiple(of: 2) else { return nil }
        var out = Data()
        for i in stride(from: 0, to: digits.count, by: 2) {
            guard let b = UInt8(String(decoding: digits[i...i + 1], as: UTF8.self), radix: 16) else { return nil }
            out.append(b)
        }
        return out
    }

    private static func mac(_ key: Data, _ parts: [String], _ body: Data = Data()) -> String {
        var m = Data((["laserlive-remote-1"] + parts).joined(separator: "\n").utf8)
        m.append(body)
        return hex(HMAC<SHA256>.authenticationCode(for: m, using: SymmetricKey(data: key)))
    }

    public static func request(_ key: Data, path: String, body: Data) -> String {
        mac(key, ["request", path, ""], body)
    }

    public static func answer(_ key: Data, to request: String, body: Data) -> String {
        mac(key, ["answer", request, ""], body)
    }

    public static func deviceKey(secret: Data, device: String, nonce: String, salt: String) -> String {
        mac(secret, ["device key", device, nonce, salt])
    }
}

// MARK: - Pairing

/// The text of the QR code on the console.
public struct PairingCode: Equatable, Sendable {
    public let host: String
    public let port: Int
    public let computer: String
    let secret: Data

    public init?(_ text: String) {
        guard let c = URLComponents(string: text), c.scheme == "laserlive", c.host == "pair" else { return nil }
        let q = Dictionary((c.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { a, _ in a })
        guard let host = q["h"], Pairing.isAddress(host), let port = q["p"].flatMap(Int.init), (1...65535).contains(port),
              let secret = q["s"].flatMap(Signing.bytes(hex:)), secret.count == 32 else { return nil }
        self.host = host
        self.port = port
        self.secret = secret
        computer = q["n"].flatMap { $0.isEmpty ? nil : String($0.prefix(40)) } ?? host
    }
}

/// One paired computer. The key stays in the Keychain of the phone.
public struct Pairing: Codable, Equatable, Sendable {
    public var host: String
    public let port: Int
    public let computer: String
    let device: String
    let key: String

    /// A plain IPv4 address. Nothing else goes into a URL here.
    public static func isAddress(_ s: String) -> Bool {
        let parts = s.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 4 && parts.allSatisfy { !$0.isEmpty && $0.count <= 3 && $0.allSatisfy(\.isASCII) && UInt8($0) != nil }
    }
}
