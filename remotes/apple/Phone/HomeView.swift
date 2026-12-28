import RemoteKit
import SwiftUI

/// Pair, show the link, forget a computer, and explain Return to Clock.
struct HomeView: View {
    @ObservedObject var hub: Hub
    @Binding var look: Look
    @Environment(\.scenePhase) private var phase
    @State private var scanning = false
    @State private var offered: PairingCode?
    @State private var forgetting = false
    @State private var moving = false
    @State private var address = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text("Laser Live").font(.title2.bold())
                Spacer()
                Picker("Appearance", selection: $look) { ForEach(Look.allCases) { Text($0.name).tag($0) } }
                    .pickerStyle(.segmented).frame(width: 190)
            }
            if let p = hub.pairing { computer(p) } else { welcome }
            watch
            Spacer(minLength: 0)
            Text("A remote, not an emergency stop. Keep the keys and the E\u{2011}stop within reach.")
                .font(.footnote).foregroundStyle(.secondary)
        }
        .padding(20)
        .background(Color(.systemGroupedBackground))
        .task(id: phase) {
            while phase == .active, !Task.isCancelled {
                await hub.check()
                try? await Task.sleep(for: .seconds(1))
            }
        }
        .sheet(isPresented: $scanning) { ScanView { offered = $0; scanning = false } }
        // Also reached from the iPhone's own Camera, so it asks before it pairs.
        .onOpenURL { offered = PairingCode($0.absoluteString); if offered == nil { hub.message = "That is not a Laser Live pairing code." } }
        .alert("Pair with \(offered?.computer ?? "")?", isPresented: Binding { offered != nil && !scanning } set: { if !$0 { offered = nil } }, presenting: offered) { c in
            Button("Pair") { Task { await hub.pair(c) } }
            Button("Cancel", role: .cancel) {}
        } message: { c in
            Text("\(c.host)\(hub.pairing.map { ". This replaces \($0.computer)." } ?? "")")
        }
        .alert("Laser Live", isPresented: Binding { hub.message != nil } set: { if !$0 { hub.message = nil } }) { Button("OK") {} } message: { Text(hub.message ?? "") }
        .alert("Forget this computer?", isPresented: $forgetting) {
            Button("Forget", role: .destructive) { hub.forget() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Your watch stops working until you pair again. Also remove this iPhone in Laser Live, under Setup, Inputs, Watch.") }
        .alert("Change address", isPresented: $moving) {
            TextField("192.168.1.20", text: $address).keyboardType(.decimalPad)
            Button("Save") { hub.move(to: address.replacingOccurrences(of: ",", with: ".")) }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Laser Live shows it under Setup, Inputs, Watch.") }
    }

    private var welcome: some View {
        card {
            Text("Pair with your computer").font(.headline)
            Text("In Laser Live, open Setup, Inputs, Watch. Turn it on and choose Add a watch.").foregroundStyle(.secondary)
            Button { scanning = true } label: { Text(hub.working ? "Pairing" : "Pair").frame(maxWidth: .infinity, minHeight: 32) }
                .buttonStyle(.borderedProminent).disabled(hub.working)
        }
    }

    private func computer(_ p: Pairing) -> some View {
        card {
            HStack {
                Text(p.computer).font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer()
                Label(hub.status != nil ? "Connected" : hub.problem == nil ? "Connecting" : "No link", systemImage: hub.status != nil ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .fixedSize()
                    .foregroundStyle(hub.status != nil ? .green : .orange).font(.subheadline.weight(.semibold))
            }
            Text(state).font(.title3.weight(.semibold)).accessibilityIdentifier("state")
            Text(verbatim: "\(p.host):\(p.port)").font(.footnote.monospaced()).foregroundStyle(.secondary)
            HStack {
                Button("Change address") { address = p.host; moving = true }
                Button("Pair again") { scanning = true }
                Button("Forget", role: .destructive) { forgetting = true }
            }
            .buttonStyle(.bordered).font(.subheadline)
        }
    }

    private var state: String {
        guard let s = hub.status else { return hub.problem?.text ?? "Checking" }
        let word = s.laserOn ? "Laser on" : !s.dark ? "Not confirmed off" : s.output == "armed" ? "Armed, dark" : "Disarmed"
        return s.simulator ? "\(word), simulator" : word
    }

    private var watch: some View {
        card {
            Text("Apple Watch").font(.headline)
            Text(hub.watchReady ? "The app is on your watch." : "Install Laser Live from the Watch app on this iPhone.").foregroundStyle(.secondary)
            Text("To keep the remote on screen during a show, open Settings on the watch, then General, Return to Clock, Laser Live, and choose the longest time.").font(.subheadline).foregroundStyle(.secondary)
        }
    }

    private func card(@ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 10, content: content)
            .frame(maxWidth: .infinity, alignment: .leading).padding(16)
            .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 14))
    }
}
