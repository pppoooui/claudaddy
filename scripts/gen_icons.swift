import AppKit
import CoreGraphics
import Foundation

func roundedShieldPath(cx: CGFloat, s: CGFloat) -> CGPath {
    let topY = s * 0.790
    let shoulderY = s * 0.700
    let midY = s * 0.455
    let botY = s * 0.202
    let halfW = s * 0.284
    let cornerR = s * 0.036

    let p = CGMutablePath()
    let topApex = CGPoint(x: cx, y: topY)
    let rightShoulder = CGPoint(x: cx + halfW, y: shoulderY)
    let rightMid = CGPoint(x: cx + halfW, y: midY)
    let leftShoulder = CGPoint(x: cx - halfW, y: shoulderY)
    let leftMid = CGPoint(x: cx - halfW, y: midY)
    let botApex = CGPoint(x: cx, y: botY)

    p.move(to: CGPoint(x: cx - halfW * 0.14, y: topY - (topY - shoulderY) * 0.14))
    p.addArc(tangent1End: topApex, tangent2End: rightShoulder, radius: cornerR)
    p.addArc(tangent1End: rightShoulder, tangent2End: rightMid, radius: cornerR)
    p.addLine(to: rightMid)
    p.addCurve(
        to: botApex,
        control1: CGPoint(x: cx + halfW, y: s * 0.305),
        control2: CGPoint(x: cx + halfW * 0.42, y: s * 0.228)
    )
    p.addCurve(
        to: leftMid,
        control1: CGPoint(x: cx - halfW * 0.42, y: s * 0.228),
        control2: CGPoint(x: cx - halfW, y: s * 0.305)
    )
    p.addArc(tangent1End: leftShoulder, tangent2End: topApex, radius: cornerR)
    p.closeSubpath()
    return p
}

func drawBlackSpark(cg: CGContext, center: CGPoint, radius: CGFloat) {
    let rays: [(angleDeg: CGFloat, lengthRatio: CGFloat, tipWidthRatio: CGFloat, baseOffsetRatio: CGFloat)] = [
        (  8.0, 0.96, 0.145, 0.14),
        ( 42.0, 0.86, 0.125, 0.15),
        ( 76.0, 1.00, 0.150, 0.13),
        (110.0, 0.84, 0.130, 0.15),
        (142.0, 0.97, 0.148, 0.14),
        (176.0, 0.88, 0.130, 0.15),
        (208.0, 0.99, 0.152, 0.13),
        (242.0, 0.85, 0.128, 0.15),
        (274.0, 0.95, 0.146, 0.14),
        (308.0, 0.89, 0.132, 0.14),
        (338.0, 0.92, 0.140, 0.14),
    ]

    let matteBlack = NSColor(calibratedRed: 0.075, green: 0.075, blue: 0.075, alpha: 1.0).cgColor
    cg.saveGState()
    cg.setFillColor(matteBlack)

    let hubR = radius * 0.255
    cg.fillEllipse(in: CGRect(x: center.x - hubR, y: center.y - hubR, width: hubR * 2, height: hubR * 2))

    for ray in rays {
        let rad = ray.angleDeg * .pi / 180.0
        cg.saveGState()
        cg.translateBy(x: center.x, y: center.y)
        cg.rotate(by: rad)

        let len = radius * ray.lengthRatio
        let baseHalfW = radius * 0.056
        let tipHalfW = radius * (ray.tipWidthRatio * 0.5)
        let tipR = tipHalfW

        let path = CGMutablePath()
        path.move(to: CGPoint(x: radius * ray.baseOffsetRatio, y: -baseHalfW))
        path.addLine(to: CGPoint(x: len - tipR, y: -tipHalfW))
        path.addArc(
            center: CGPoint(x: len - tipR, y: 0),
            radius: tipR,
            startAngle: -.pi / 2,
            endAngle: .pi / 2,
            clockwise: false
        )
        path.addLine(to: CGPoint(x: radius * ray.baseOffsetRatio, y: baseHalfW))
        path.closeSubpath()

        cg.addPath(path)
        cg.fillPath()
        cg.restoreGState()
    }
    cg.restoreGState()
}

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
    cg.setAllowsAntialiasing(true)
    cg.setShouldAntialias(true)
    cg.clear(CGRect(x: 0, y: 0, width: s, height: s))

    // macOS HIG rounded squircle (warm alabaster white)
    let inset = s * 0.08
    let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
    let radius = rect.width * 0.225
    let bgPath = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)

    cg.saveGState()
    cg.setShadow(
        offset: CGSize(width: 0, height: -s * 0.012),
        blur: s * 0.026,
        color: NSColor(calibratedWhite: 0.0, alpha: 0.14).cgColor
    )
    cg.addPath(bgPath)
    cg.setFillColor(NSColor(calibratedRed: 0.996, green: 0.993, blue: 0.986, alpha: 1.0).cgColor)
    cg.fillPath()
    cg.restoreGState()

    cg.saveGState()
    cg.addPath(bgPath)
    cg.clip()
    let bgColors = [
        NSColor(calibratedRed: 0.957, green: 0.946, blue: 0.925, alpha: 1.0).cgColor,
        NSColor(calibratedRed: 0.992, green: 0.989, blue: 0.980, alpha: 1.0).cgColor,
        NSColor(calibratedRed: 1.000, green: 1.000, blue: 0.998, alpha: 1.0).cgColor,
    ] as CFArray
    let bgGrad = CGGradient(
        colorsSpace: CGColorSpaceCreateDeviceRGB(),
        colors: bgColors,
        locations: [0.0, 0.58, 1.0]
    )!
    cg.drawLinearGradient(
        bgGrad,
        start: CGPoint(x: rect.midX, y: rect.minY),
        end: CGPoint(x: rect.midX, y: rect.maxY),
        options: []
    )
    cg.restoreGState()

    cg.addPath(bgPath)
    cg.setStrokeColor(NSColor(calibratedRed: 0.12, green: 0.11, blue: 0.10, alpha: 0.11).cgColor)
    cg.setLineWidth(max(1.0, s * 0.010))
    cg.strokePath()

    // Warm terracotta shield outline
    let cx = s * 0.50
    let shield = roundedShieldPath(cx: cx, s: s)

    cg.saveGState()
    cg.setShadow(
        offset: CGSize(width: 0, height: -s * 0.010),
        blur: s * 0.022,
        color: NSColor(calibratedRed: 0.14, green: 0.11, blue: 0.09, alpha: 0.08).cgColor
    )
    cg.addPath(shield)
    cg.setFillColor(NSColor(calibratedRed: 1.0, green: 0.999, blue: 0.996, alpha: 1.0).cgColor)
    cg.fillPath()
    cg.restoreGState()

    cg.saveGState()
    cg.addPath(shield)
    cg.setStrokeColor(NSColor(calibratedRed: 0.851, green: 0.467, blue: 0.341, alpha: 0.96).cgColor)
    cg.setLineWidth(max(1.8, s * 0.029))
    cg.setLineJoin(.round)
    cg.setLineCap(.round)
    cg.strokePath()
    cg.restoreGState()

    // Matte black asymmetric sunburst centered inside shield
    drawBlackSpark(cg: cg, center: CGPoint(x: cx, y: s * 0.515), radius: s * 0.195)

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

renderIcon(size: 32, outputPath: (outDir as NSString).appendingPathComponent("32x32.png"))
renderIcon(size: 128, outputPath: (outDir as NSString).appendingPathComponent("128x128.png"))
renderIcon(size: 256, outputPath: (outDir as NSString).appendingPathComponent("128x128@2x.png"))
renderIcon(size: 512, outputPath: (outDir as NSString).appendingPathComponent("icon.png"))
print("Rendered ClauDaddy white-shield black-spark iconset into \(outDir)")
