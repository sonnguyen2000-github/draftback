import AppKit
import Foundation

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: swift generate-dmg-bg.swift <output-png> [version]\n", stderr)
    exit(1)
}

let outputPath = CommandLine.arguments[1]
let version = CommandLine.arguments.count >= 3 ? CommandLine.arguments[2] : "0.1.0"

let widthPt: CGFloat = 660
let heightPt: CGFloat = 400
let scale: Int = 2

guard let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil,
    pixelsWide: Int(widthPt) * scale,
    pixelsHigh: Int(heightPt) * scale,
    bitsPerSample: 8,
    samplesPerPixel: 4,
    hasAlpha: true,
    isPlanar: false,
    colorSpaceName: .deviceRGB,
    bytesPerRow: 0,
    bitsPerPixel: 0
) else {
    fputs("error: failed to allocate NSBitmapImageRep\n", stderr)
    exit(1)
}
rep.size = NSSize(width: widthPt, height: heightPt)

NSGraphicsContext.saveGraphicsState()
guard let ctx = NSGraphicsContext(bitmapImageRep: rep) else {
    fputs("error: failed to create NSGraphicsContext\n", stderr)
    exit(1)
}
NSGraphicsContext.current = ctx

// Vibrant gradient frame (Draftback blue -> indigo -> cyan)
let outerRect = NSRect(x: 0, y: 0, width: widthPt, height: heightPt)
let leftColor = NSColor(srgbRed: 0.42, green: 0.36, blue: 0.94, alpha: 1.0)
let midColor = NSColor(srgbRed: 0.23, green: 0.51, blue: 0.96, alpha: 1.0)
let rightColor = NSColor(srgbRed: 0.08, green: 0.72, blue: 0.90, alpha: 1.0)
if let gradient = NSGradient(colors: [leftColor, midColor, rightColor]) {
    gradient.draw(in: outerRect, angle: -18)
}

// Soft inner white card with subtle drop shadow (Vivaldi-style)
let inset: CGFloat = 18
let cardRect = NSRect(x: inset, y: inset, width: widthPt - inset * 2, height: heightPt - inset * 2)
let cardPath = NSBezierPath(roundedRect: cardRect, xRadius: 12, yRadius: 12)

NSGraphicsContext.saveGraphicsState()
let shadow = NSShadow()
shadow.shadowColor = NSColor.black.withAlphaComponent(0.18)
shadow.shadowOffset = NSSize(width: 0, height: -2)
shadow.shadowBlurRadius = 12
shadow.set()
NSColor.white.setFill()
cardPath.fill()
NSGraphicsContext.restoreGraphicsState()

// Center drag arrow (between Draftback.app at x=185 and Applications at x=475)
let arrowY: CGFloat = 212
let arrowColor = NSColor(srgbRed: 0.62, green: 0.67, blue: 0.74, alpha: 0.90)
let arrowPath = NSBezierPath()
arrowPath.lineCapStyle = .round
arrowPath.lineJoinStyle = .round
arrowPath.lineWidth = 3.5
arrowPath.move(to: NSPoint(x: 300, y: arrowY))
arrowPath.line(to: NSPoint(x: 358, y: arrowY))
arrowPath.move(to: NSPoint(x: 344, y: arrowY + 12))
arrowPath.line(to: NSPoint(x: 360, y: arrowY))
arrowPath.line(to: NSPoint(x: 344, y: arrowY - 12))
arrowColor.setStroke()
arrowPath.stroke()

// Subtle caption inside bottom of white card
let centerStyle = NSMutableParagraphStyle()
centerStyle.alignment = .center
let footAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 12, weight: .medium),
    .foregroundColor: NSColor(srgbRed: 0.45, green: 0.49, blue: 0.56, alpha: 1.0),
    .paragraphStyle: centerStyle,
]
let caption = "Drag Draftback v\(version) to Applications to install" as NSString
caption.draw(in: NSRect(x: inset, y: inset + 16, width: widthPt - inset * 2, height: 18), withAttributes: footAttrs)

NSGraphicsContext.restoreGraphicsState()

guard let pngData = rep.representation(using: .png, properties: [:]) else {
    fputs("error: failed to encode PNG\n", stderr)
    exit(1)
}

do {
    try pngData.write(to: URL(fileURLWithPath: outputPath), options: .atomic)
} catch {
    fputs("error: failed to write \(outputPath): \(error)\n", stderr)
    exit(1)
}
