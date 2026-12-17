import AppKit
import Foundation

guard CommandLine.arguments.count >= 2 else {
    fputs("Usage: swift generate-dmg-bg.swift <output-png> [version]\n", stderr)
    exit(1)
}

let outputPath = CommandLine.arguments[1]
_ = CommandLine.arguments.count >= 3 ? CommandLine.arguments[2] : "0.1.0"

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

// Clean macOS-style installer background (light neutral, like a native DMG drop target).
let fullRect = NSRect(x: 0, y: 0, width: widthPt, height: heightPt)
let topColor = NSColor(srgbRed: 0.988, green: 0.988, blue: 0.992, alpha: 1.0)
let bottomColor = NSColor(srgbRed: 0.949, green: 0.949, blue: 0.957, alpha: 1.0)
if let gradient = NSGradient(starting: bottomColor, ending: topColor) {
    gradient.draw(in: fullRect, angle: 90)
} else {
    topColor.setFill()
    fullRect.fill()
}

// Title: centered near the top.
let titleStyle = NSMutableParagraphStyle()
titleStyle.alignment = .center
let titleAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 24, weight: .semibold),
    .foregroundColor: NSColor(srgbRed: 0.075, green: 0.075, blue: 0.085, alpha: 1.0),
    .paragraphStyle: titleStyle,
]
let title = "Drag Draftback to Applications" as NSString
title.draw(
    in: NSRect(x: 0, y: heightPt - 104, width: widthPt, height: 36),
    withAttributes: titleAttrs
)

// Blue drag arrow between the app icon (x=170) and Applications (x=490).
let arrowCenterTop: CGFloat = 205
let arrowY = heightPt - arrowCenterTop
let arrowColor = NSColor(srgbRed: 0.075, green: 0.42, blue: 0.98, alpha: 1.0)
let arrowPath = NSBezierPath()
arrowPath.lineCapStyle = .round
arrowPath.lineJoinStyle = .round
arrowPath.lineWidth = 7.5
arrowPath.move(to: NSPoint(x: 272, y: arrowY))
arrowPath.line(to: NSPoint(x: 384, y: arrowY))
arrowPath.move(to: NSPoint(x: 362, y: arrowY + 16))
arrowPath.line(to: NSPoint(x: 390, y: arrowY))
arrowPath.line(to: NSPoint(x: 362, y: arrowY - 16))
arrowColor.setStroke()
arrowPath.stroke()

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
