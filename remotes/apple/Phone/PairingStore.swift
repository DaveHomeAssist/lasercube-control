import Foundation
import RemoteKit
import Security

/// The paired computer and its key, in the Keychain of this phone only.
enum PairingStore {
    private static let item: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "com.systembydave.laserlive.pairing",
        kSecAttrAccount as String: "computer",
    ]

    static func load() -> Pairing? {
        var out: CFTypeRef?
        let q = item.merging([kSecReturnData as String: true]) { $1 }
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return try? JSONDecoder().decode(Pairing.self, from: d)
    }

    static func save(_ p: Pairing?) -> Bool {
        SecItemDelete(item as CFDictionary)
        guard let p else { return true }
        guard let d = try? JSONEncoder().encode(p) else { return false }
        // The watch wakes this app while the phone is locked in a pocket, so the
        // key has to be readable then. It never leaves this phone in a backup.
        let add: [String: Any] = [kSecValueData as String: d, kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        return SecItemAdd(item.merging(add) { $1 } as CFDictionary, nil) == errSecSuccess
    }
}
