import AppKit
import CoreImage
import SwiftUI

private enum SupportQRMethod: String, CaseIterable, Identifiable {
    case vietQR = "VietQR (Vietnam)"
    case paypal = "PayPal QR"

    var id: String { rawValue }
}

struct SupportView: View {
    let onClose: () -> Void

    @State private var copiedAccount = false
    @State private var qrMethod: SupportQRMethod = .vietQR

    private static let paypalURL = URL(string: "https://paypal.me/nsonnh")!
    private static let paypalPayload = "https://paypal.me/nsonnh"
    private static let accountNumber = "19071652424010"
    private static let vietQRPayload = "00020101021138580010A000000727012800069704070114190716524240100208QRIBFTTA5204601153037045802VN5903TCB6005Hanoi6304d9df"

    private var qrImage: NSImage? {
        let payload = qrMethod == .vietQR ? Self.vietQRPayload : Self.paypalPayload
        return Self.makeQRImage(from: payload)
    }

    var body: some View {
        VStack(spacing: 12) {
            HStack {
                Label("Support Draftback", systemImage: "cup.and.saucer.fill")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(.orange)
                Spacer()
                Button {
                    onClose()
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 18))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close")
            }

            Text("Draftback is free & open source. If it saves your unsaved text, consider buying me a coffee — thank you!")
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)

            Button {
                NSWorkspace.shared.open(Self.paypalURL)
            } label: {
                Label("Donate via PayPal", systemImage: "link")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)

            HStack {
                Rectangle().fill(.separator).frame(height: 1)
                Text("or scan QR")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .fixedSize()
                Rectangle().fill(.separator).frame(height: 1)
            }

            Picker("QR type", selection: $qrMethod) {
                ForEach(SupportQRMethod.allCases) { method in
                    Text(method.rawValue).tag(method)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()

            if let qrImage {
                Image(nsImage: qrImage)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: 184, height: 184)
                    .padding(10)
                    .background(Color.white, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10)
                            .strokeBorder(.separator.opacity(0.5), lineWidth: 0.5)
                    )
            }

            if qrMethod == .vietQR {
                VStack(spacing: 2) {
                    Text("NGUYEN HONG SON")
                        .font(.system(size: 13, weight: .semibold))
                    Text("Techcombank · 1907 1652 4240 10")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }

                HStack(spacing: 8) {
                    Button(copiedAccount ? "Copied!" : "Copy Account Number") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(Self.accountNumber, forType: .string)
                        copiedAccount = true
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedAccount = false
                        }
                    }
                    Button("PayPal.Me") {
                        NSWorkspace.shared.open(Self.paypalURL)
                    }
                    Button("Close") {
                        onClose()
                    }
                }
                .controlSize(.small)
            } else {
                VStack(spacing: 2) {
                    Text("PayPal · nsonnh")
                        .font(.system(size: 13, weight: .semibold))
                    Text("Scan with camera or PayPal app to open paypal.me/nsonnh")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }

                HStack(spacing: 8) {
                    Button("Open PayPal.Me") {
                        NSWorkspace.shared.open(Self.paypalURL)
                    }
                    Button("Copy Link") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(Self.paypalPayload, forType: .string)
                    }
                    Button("Close") {
                        onClose()
                    }
                }
                .controlSize(.small)
            }
        }
        .padding(22)
        .frame(width: 350)
    }

    private static func makeQRImage(from payload: String) -> NSImage? {
        guard let data = payload.data(using: .utf8),
              let filter = CIFilter(name: "CIQRCodeGenerator") else {
            return nil
        }
        filter.setValue(data, forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 10, y: 10))
        let rep = NSBitmapImageRep(ciImage: scaled)
        guard let png = rep.representation(using: .png, properties: [:]) else { return nil }
        return NSImage(data: png)
    }
}
