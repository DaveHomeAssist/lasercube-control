import AVFoundation
import RemoteKit
import SwiftUI

struct ScanView: View {
    let found: (PairingCode) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var allowed: Bool?

    var body: some View {
        VStack(spacing: 16) {
            Text("Scan the code in Laser Live").font(.headline)
            if allowed == true {
                Camera { if let c = PairingCode($0) { found(c) } }.clipShape(RoundedRectangle(cornerRadius: 14))
            } else {
                Text(allowed == nil ? "" : "Allow the camera for Laser Live in Settings, or point the iPhone's own Camera app at the code.")
                    .multilineTextAlignment(.center).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            Button("Cancel") { dismiss() }.frame(minHeight: 44)
        }
        .padding(20)
        .task { allowed = await AVCaptureDevice.requestAccess(for: .video) && AVCaptureDevice.default(for: .video) != nil }
    }

    private struct Camera: UIViewRepresentable {
        let read: (String) -> Void

        final class Preview: UIView {
            override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        }

        final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate {
            let session = AVCaptureSession()
            let queue = DispatchQueue(label: "scan")
            let read: (String) -> Void
            var done = false

            init(_ read: @escaping (String) -> Void) { self.read = read }

            func metadataOutput(_: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from _: AVCaptureConnection) {
                guard !done, let text = (objects.first as? AVMetadataMachineReadableCodeObject)?.stringValue, PairingCode(text) != nil else { return }
                done = true
                read(text)
            }
        }

        func makeCoordinator() -> Coordinator { Coordinator(read) }

        func makeUIView(context: Context) -> Preview {
            let c = context.coordinator, v = Preview(), out = AVCaptureMetadataOutput()
            if let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera), c.session.canAddInput(input), c.session.canAddOutput(out) {
                c.session.addInput(input)
                c.session.addOutput(out)
                out.setMetadataObjectsDelegate(c, queue: .main)
                out.metadataObjectTypes = [.qr]
            }
            let layer = v.layer as? AVCaptureVideoPreviewLayer
            layer?.session = c.session
            layer?.videoGravity = .resizeAspectFill
            c.queue.async { c.session.startRunning() }
            return v
        }

        func updateUIView(_: Preview, context _: Context) {}
        static func dismantleUIView(_: Preview, coordinator c: Coordinator) { c.queue.async { c.session.stopRunning() } }
    }
}
