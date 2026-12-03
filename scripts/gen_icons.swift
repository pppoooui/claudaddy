import AppKit
import CoreGraphics
import Foundation

func renderIcon(size: Int, outputPath: String) {
    let s = CGFloat(size)
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: size,
        pixelsHigh: size,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    ) else {
        fatalError("Failed to allocate bitmap")
    }

    NSGraphicsContext.saveGraphicsState()
    guard let ctx = NSGraphicsContext(bitmapImageRep: rep) else { fatalError("No context") }
    NSGraphicsContext.current = ctx
    let cg = ctx.cgContext

    // Transparent canvas
    cg.clear(CGRect(x: 0, y: 0, width: s, height: s))

    // macOS rounded squircle background inset slightly for Apple HIG padding
    let inset = s * 0.08
    let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
    let radius = rect.width * 0.225
    let path = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)

    cg.saveGState()
    cg.addPath(path)
    cg.clip()

    // Deep obsidian-indigo gradient background
    let colors = [
        NSColor(calibratedRed: 0.07, green: 0.09, blue: 0.16, alpha: 1.0).cgColor,
        NSColor(calibratedRed: 0.12, green: 0.15, blue: 0.30, alpha: 1.0).cgColor,
        NSColor(calibratedRed: 0.24, green: 0.20, blue: 0.48, alpha: 1.0).cgColor,
    ] as CFArray
    let grad = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0.0, 0.55, 1.0])!
    cg.drawLinearGradient(
        grad,
        start: CGPoint(x: rect.minX, y: rect.minY),
        end: CGPoint(x: rect.maxX, y: rect.maxY),
        options: []
    )

    // Subtle radial glow
    let glowColors = [
        NSColor(calibratedRed: 0.38, green: 0.52, blue: 1.0, alpha: 0.32).cgColor,
        NSColor(calibratedRed: 0.15, green: 0.80, blue: 0.90, alpha: 0.0).cgColor,
    ] as CFArray
    let glow = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: glowColors, locations: [0.0, 1.0])!
    cg.drawRadialGradient(
        glow,
        startCenter: CGPoint(x: s * 0.62, y: s * 0.70),
        startRadius: 0,
        endCenter: CGPoint(x: s * 0.5, y: s * 0.5),
        endRadius: s * 0.52,
        options: []
    )
    cg.restoreGState()

    // Subtle crisp border highlight
    cg.addPath(path)
    cg.setStrokeColor(NSColor(calibratedWhite: 1.0, alpha: 0.18).cgColor)
    cg.setLineWidth(max(1.0, s * 0.012))
    cg.strokePath()

    // Shield outline representing zero-leak VM isolation
    let shield = CGMutablePath()
    let cx = s * 0.5
    let topY = s * 0.77
    let shoulderY = s * 0.67
    let midY = s * 0.44
    let botY = s * 0.22
    let halfW = s * 0.26
    shield.move(to: CGPoint(x: cx, y: topY))
    shield.addLine(to: CGPoint(x: cx + halfW, y: shoulderY))
    shield.addLine(to: CGPoint(x: cx + halfW, y: midY))
    shield.addQuadCurve(to: CGPoint(x: cx, y: botY), control: CGPoint(x: cx + halfW * 0.85, y: s * 0.28))
    shield.addQuadCurve(to: CGPoint(x: cx - halfW, y: midY), control: CGPoint(x: cx - halfW * 0.85, y: s * 0.28))
    shield.addLine(to: CGPoint(x: cx - halfW, y: shoulderY))
    shield.closeSubpath()

    cg.saveGState()
    cg.addPath(shield)
    cg.setFillColor(NSColor(calibratedRed: 0.05, green: 0.07, blue: 0.12, alpha: 0.55).cgColor)
    cg.fillPath()
    cg.addPath(shield)
    cg.setStrokeColor(NSColor(calibratedRed: 0.52, green: 0.65, blue: 1.0, alpha: 0.90).cgColor)
    cg.setLineWidth(max(1.5, s * 0.024))
    cg.setLineJoin(.round)
    cg.strokePath()
    cg.restoreGState()

    // Crisp terminal prompt ">_" inside shield
    cg.saveGState()
    cg.setStrokeColor(NSColor(calibratedRed: 0.22, green: 0.88, blue: 0.78, alpha: 1.0).cgColor)
    cg.setLineWidth(max(2.0, s * 0.042))
    cg.setLineCap(.round)
    cg.setLineJoin(.round)

    // ">" chevron
    cg.move(to: CGPoint(x: s * 0.37, y: s * 0.58))
    cg.addLine(to: CGPoint(x: s * 0.47, y: s * 0.49))
    cg.addLine(to: CGPoint(x: s * 0.37, y: s * 0.40))
    cg.strokePath()

    // "_" cursor bar
    cg.setStrokeColor(NSColor(calibratedWhite: 0.96, alpha: 1.0).cgColor)
    cg.move(to: CGPoint(x: s * 0.52, y: s * 0.40))
    cg.addLine(to: CGPoint(x: s * 0.64, y: s * 0.40))
    cg.strokePath()
    cg.restoreGState()

    NSGraphicsContext.restoreGraphicsState()

    guard let png = rep.representation(using: .png, properties: [:]) else {
        fatalError("PNG encoding failed")
    }
    try! png.write(to: URL(fileURLWithPath: outputPath))
}

let outDir = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "."
let fm = FileManager.default
try! fm.createDirectory(atPath: outDir, withIntermediateDirectories: true)

let iconsetDir = (outDir as NSString).appendingPathComponent("ClauDaddy.iconset")
try? fm.removeItem(atPath: iconsetDir)
try! fm.createDirectory(atPath: iconsetDir, withIntermediateDirectories: true)

let sizes: [(String, Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

for (name, sz) in sizes {
    renderIcon(size: sz, outputPath: (iconsetDir as NSString).appendingPathComponent(name))
}

// Also output Tauri expected PNGs
renderIcon(size: 32, outputPath: (outDir as NSString).appendingPathComponent("32x32.png"))
renderIcon(size: 128, outputPath: (outDir as NSString).appendingPathComponent("128x128.png"))
renderIcon(size: 256, outputPath: (outDir as NSString).appendingPathComponent("128x128@2x.png"))
renderIcon(size: 512, outputPath: (outDir as NSString).appendingPathComponent("icon.png"))
print("Rendered iconset and PNGs into \(outDir)")
