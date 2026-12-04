#!/usr/bin/env swift
import Cocoa
import CoreGraphics

// Generates a crisp HiDPI DMG background (660x420 pt logical: 1x 660x420 @72dpi + 2x 1320x840 @144dpi)
// matching ClauDaddy's warm Claude-inspired palette with a terracotta drag arrow.
// - If outPath ends with .tiff / .tif, writes an Apple-standard dual-resolution HiDPI TIFF via tiffutil.
// - Otherwise writes a 2x Retina (144 DPI) PNG.
let args = CommandLine.arguments
let outPath = args.count > 1 ? args[1] : "dmg-bg.tiff"
let version = args.count > 2 ? args[2] : "1.1.3"

let ptW: CGFloat = 660
let ptH: CGFloat = 420

func renderBitmap(scale: CGFloat) -> NSBitmapImageRep {
    let pxW = Int(ptW * scale)
    let pxH = Int(ptH * scale)

    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: pxW,
        pixelsHigh: pxH,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    ) else {
        fputs("Failed to allocate bitmap\n", stderr)
        exit(1)
    }
    // Logical size is always 660x420 pt -> 72 DPI for 1x, 144 DPI for 2x
    rep.size = NSSize(width: ptW, height: ptH)

    NSGraphicsContext.saveGraphicsState()
    guard let ctx = NSGraphicsContext(bitmapImageRep: rep) else {
        fputs("Failed to create NSGraphicsContext\n", stderr)
        exit(1)
    }
    NSGraphicsContext.current = ctx
    let cg = ctx.cgContext

    // Flip coordinate system to top-left origin (matches Finder item coordinates!)
    cg.translateBy(x: 0, y: ptH)
    cg.scaleBy(x: 1, y: -1)
    cg.setAllowsAntialiasing(true)
    cg.setShouldAntialias(true)

    let colorSpace = CGColorSpaceCreateDeviceRGB()

    // 1. Warm ivory-cream subtle vertical gradient background
    let bgColors = [
        CGColor(red: 0.988, green: 0.984, blue: 0.973, alpha: 1.0), // #FCFBF8
        CGColor(red: 0.953, green: 0.945, blue: 0.925, alpha: 1.0), // #F3F1EC
    ] as CFArray
    if let grad = CGGradient(colorsSpace: colorSpace, colors: bgColors, locations: [0.0, 1.0]) {
        cg.drawLinearGradient(
            grad,
            start: CGPoint(x: 0, y: 0),
            end: CGPoint(x: 0, y: ptH),
            options: []
        )
    }

    // 2. Soft subtle terracotta ambient glow behind center arrow (startRadius=0 -> zero center artifact)
    let glowColors = [
        CGColor(red: 0.851, green: 0.467, blue: 0.341, alpha: 0.08),
        CGColor(red: 0.851, green: 0.467, blue: 0.341, alpha: 0.0),
    ] as CFArray
    if let radial = CGGradient(colorsSpace: colorSpace, colors: glowColors, locations: [0.0, 1.0]) {
        cg.drawRadialGradient(
            radial,
            startCenter: CGPoint(x: ptW / 2, y: 206),
            startRadius: 0,
            endCenter: CGPoint(x: ptW / 2, y: 206),
            endRadius: 240,
            options: [.drawsBeforeStartLocation]
        )
    }

    // 3. Two refined soft rounded drop-zone pedestals behind ClauDaddy.app (left) and Applications (right)
    //    Finder places ClauDaddy.app at (175, 200) and Applications at (485, 200) with 112pt icons.
    //    Icon occupies y=144..256 and filename label occupies y=262..282, centered inside y=128..300.
    func drawPedestal(centerX: CGFloat, cardCenterY: CGFloat, dashed: Bool) {
        let w: CGFloat = 162
        let h: CGFloat = 172
        let rect = CGRect(x: centerX - w / 2, y: cardCenterY - h / 2, width: w, height: h)
        let path = CGPath(roundedRect: rect, cornerWidth: 26, cornerHeight: 26, transform: nil)

        cg.saveGState()
        if !dashed {
            cg.setShadow(
                offset: CGSize(width: 0, height: -4),
                blur: 18,
                color: CGColor(red: 0.12, green: 0.11, blue: 0.10, alpha: 0.065)
            )
            cg.setFillColor(CGColor(red: 1.0, green: 1.0, blue: 1.0, alpha: 0.90))
            cg.addPath(path)
            cg.fillPath()
        } else {
            cg.setFillColor(CGColor(red: 1.0, green: 1.0, blue: 1.0, alpha: 0.56))
            cg.addPath(path)
            cg.fillPath()
        }
        cg.restoreGState()

        cg.saveGState()
        cg.addPath(path)
        if dashed {
            cg.setStrokeColor(CGColor(red: 0.851, green: 0.467, blue: 0.341, alpha: 0.52))
            cg.setLineWidth(1.6)
            cg.setLineDash(phase: 0, lengths: [6, 5])
        } else {
            cg.setStrokeColor(CGColor(red: 0.88, green: 0.867, blue: 0.835, alpha: 0.92))
            cg.setLineWidth(1.2)
        }
        cg.strokePath()
        cg.restoreGState()
    }

    drawPedestal(centerX: 175, cardCenterY: 214, dashed: false)
    drawPedestal(centerX: 485, cardCenterY: 214, dashed: true)

    // 4. Crisp modern terracotta drag arrow centered between pedestals (x = 278..382, y = 200)
    cg.saveGState()
    let arrowY: CGFloat = 200
    let startX: CGFloat = 278
    let endX: CGFloat = 382
    let arrowColor = CGColor(red: 0.851, green: 0.467, blue: 0.341, alpha: 1.0) // #D97757

    // Subtle trailing dots for directional motion
    for (i, alpha) in [(0, 0.25), (1, 0.48), (2, 0.72)] as [(Int, CGFloat)] {
        let cx = startX + CGFloat(i) * 14
        cg.setFillColor(CGColor(red: 0.851, green: 0.467, blue: 0.341, alpha: alpha))
        cg.fillEllipse(in: CGRect(x: cx - 3, y: arrowY - 3, width: 6, height: 6))
    }

    // Smooth arrow shaft + chevron head
    cg.setStrokeColor(arrowColor)
    cg.setLineWidth(3.8)
    cg.setLineCap(.round)
    cg.setLineJoin(.round)

    cg.beginPath()
    cg.move(to: CGPoint(x: startX + 42, y: arrowY))
    cg.addLine(to: CGPoint(x: endX, y: arrowY))
    cg.strokePath()

    cg.beginPath()
    cg.move(to: CGPoint(x: endX - 15, y: arrowY - 14))
    cg.addLine(to: CGPoint(x: endX + 1, y: arrowY))
    cg.addLine(to: CGPoint(x: endX - 15, y: arrowY + 14))
    cg.strokePath()
    cg.restoreGState()

    // Helper for crisp top-left text rendering (flip back locally for NSAttributedString)
    func drawCenteredText(
        _ text: String,
        yTop: CGFloat,
        font: NSFont,
        color: NSColor,
        kern: CGFloat = 0
    ) {
        let style = NSMutableParagraphStyle()
        style.alignment = .center
        let attrs: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: color,
            .paragraphStyle: style,
            .kern: kern,
        ]
        let str = NSAttributedString(string: text, attributes: attrs)
        let size = str.size()
        cg.saveGState()
        cg.translateBy(x: 0, y: ptH)
        cg.scaleBy(x: 1, y: -1)
        let drawY = ptH - yTop - size.height
        str.draw(in: CGRect(x: 0, y: drawY, width: ptW, height: size.height + 6))
        cg.restoreGState()
    }

    // 5. Title & clear Chinese install instruction
    drawCenteredText(
        "Claudaddy",
        yTop: 32,
        font: NSFont.systemFont(ofSize: 24, weight: .semibold),
        color: NSColor(calibratedRed: 0.122, green: 0.118, blue: 0.114, alpha: 1.0),
        kern: -0.3
    )
    drawCenteredText(
        "将左侧 Claudaddy 图标拖入右侧 Applications 完成安装",
        yTop: 66,
        font: NSFont.systemFont(ofSize: 13.5, weight: .regular),
        color: NSColor(calibratedRed: 0.44, green: 0.425, blue: 0.40, alpha: 1.0)
    )

    // 6. Quiet footer badge (leaves comfortable margin even if Finder Path Bar is visible)
    drawCenteredText(
        "Apple Silicon 原生隔离工作区 · v\(version)",
        yTop: 354,
        font: NSFont.systemFont(ofSize: 11.5, weight: .regular),
        color: NSColor(calibratedRed: 0.58, green: 0.56, blue: 0.53, alpha: 1.0)
    )

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let lower = outPath.lowercased()
if lower.hasSuffix(".tiff") || lower.hasSuffix(".tif") {
    let rep1x = renderBitmap(scale: 1.0)
    let rep2x = renderBitmap(scale: 2.0)
    let tmpDir = FileManager.default.temporaryDirectory
        .appendingPathComponent("claudaddy-dmgbg-\(UUID().uuidString)")
    do {
        try FileManager.default.createDirectory(at: tmpDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }
        let p1 = tmpDir.appendingPathComponent("bg-1x.png")
        let p2 = tmpDir.appendingPathComponent("bg-2x.png")
        guard let d1 = rep1x.representation(using: .png, properties: [:]),
              let d2 = rep2x.representation(using: .png, properties: [:]) else {
            fputs("Failed to encode PNGs\n", stderr)
            exit(1)
        }
        try d1.write(to: p1)
        try d2.write(to: p2)

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/tiffutil")
        proc.arguments = ["-cathidpicheck", p1.path, p2.path, "-out", outPath]
        try proc.run()
        proc.waitUntilExit()
        if proc.terminationStatus != 0 {
            fputs("tiffutil failed with status \(proc.terminationStatus)\n", stderr)
            exit(1)
        }
        print("Generated HiDPI DMG background TIFF: \(outPath) (660x420 @1x + 1320x840 @2x)")
    } catch {
        fputs("Failed to write HiDPI TIFF: \(error)\n", stderr)
        exit(1)
    }
} else {
    let rep2x = renderBitmap(scale: 2.0)
    guard let png = rep2x.representation(using: .png, properties: [:]) else {
        fputs("Failed to encode PNG\n", stderr)
        exit(1)
    }
    do {
        try png.write(to: URL(fileURLWithPath: outPath))
        print("Generated Retina DMG background PNG: \(outPath) (1320x840 @2x)")
    } catch {
        fputs("Failed to write PNG: \(error)\n", stderr)
        exit(1)
    }
}
