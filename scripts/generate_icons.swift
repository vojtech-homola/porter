// Draws Porter's icons and writes them to assets/. Run on macOS: swift scripts/generate_icons.swift
import CoreGraphics
import Foundation
import ImageIO

let srgb = CGColorSpace(name: CGColorSpace.sRGB)!
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: srgb, components: [r / 255, g / 255, b / 255, a])!
}
func white(_ a: CGFloat) -> CGColor { rgb(255, 255, 255, a) }
func gradient(_ colors: [CGColor]) -> CGGradient {
    CGGradient(colorsSpace: srgb, colors: colors as CFArray, locations: nil)!
}

let tileTop = rgb(84, 88, 104)
let tileBottom = rgb(24, 26, 33)
let wineTop = rgb(132, 14, 46)
let wineBottom = rgb(62, 4, 24)
let capsuleTop = rgb(236, 52, 96)
let capsuleBottom = rgb(150, 12, 58)

/// A superellipse close to Apple's continuous-corner icon shape.
func squircle(_ rect: CGRect) -> CGPath {
    let path = CGMutablePath()
    let steps = 720
    for i in 0...steps {
        let t = CGFloat(i) / CGFloat(steps) * 2 * .pi
        let (c, s) = (cos(t), sin(t))
        let x = rect.width / 2 * (c < 0 ? -1 : 1) * pow(abs(c), 0.4)
        let y = rect.height / 2 * (s < 0 ? -1 : 1) * pow(abs(s), 0.4)
        let point = CGPoint(x: rect.midX + x, y: rect.midY + y)
        if i == 0 { path.move(to: point) } else { path.addLine(to: point) }
    }
    path.closeSubpath()
    return path
}

/// Bottle outline below the capsule, in 1000-unit tile coordinates with y down.
func bottlePath() -> CGPath {
    let p = CGMutablePath()
    p.move(to: CGPoint(x: 452, y: 190))
    p.addLine(to: CGPoint(x: 452, y: 318))
    p.addCurve(
        to: CGPoint(x: 318, y: 490), control1: CGPoint(x: 452, y: 390),
        control2: CGPoint(x: 318, y: 360))
    p.addLine(to: CGPoint(x: 318, y: 806))
    p.addArc(tangent1End: CGPoint(x: 318, y: 878), tangent2End: CGPoint(x: 390, y: 878), radius: 72)
    p.addLine(to: CGPoint(x: 610, y: 878))
    p.addArc(tangent1End: CGPoint(x: 682, y: 878), tangent2End: CGPoint(x: 682, y: 806), radius: 72)
    p.addLine(to: CGPoint(x: 682, y: 490))
    p.addCurve(
        to: CGPoint(x: 548, y: 318), control1: CGPoint(x: 682, y: 360),
        control2: CGPoint(x: 548, y: 390))
    p.addLine(to: CGPoint(x: 548, y: 190))
    p.closeSubpath()
    return p
}

/// The color app icon: a glass port bottle on a graphite tile.
/// `inset` is the transparent margin around the tile; `shadow` adds a drop shadow under it.
func drawIcon(_ ctx: CGContext, size: CGFloat, inset: CGFloat, shadow: Bool) {
    let tile = size - 2 * inset
    ctx.translateBy(x: inset, y: size - inset)
    ctx.scaleBy(x: tile / 1000, y: -tile / 1000)
    let shape = squircle(CGRect(x: 0, y: 0, width: 1000, height: 1000))

    ctx.saveGState()
    if shadow {
        // Offsets are in device space, where y points up.
        ctx.setShadow(offset: CGSize(width: 0, height: -tile * 0.012), blur: tile * 0.03,
                      color: rgb(0, 0, 0, 0.35))
    }
    ctx.addPath(shape)
    ctx.setFillColor(tileBottom)
    ctx.fillPath()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(shape)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([tileTop, tileBottom]), start: CGPoint(x: 0, y: 0), end: CGPoint(x: 0, y: 1000),
        options: [])
    let glow = CGPoint(x: 300, y: 80)
    ctx.drawRadialGradient(
        gradient([white(0.22), white(0)]), startCenter: glow, startRadius: 0, endCenter: glow,
        endRadius: 700, options: [])
    ctx.restoreGState()

    // Glass rim of the tile, bright at the top.
    ctx.saveGState()
    ctx.addPath(shape)
    ctx.setLineWidth(10)
    ctx.replacePathWithStrokedPath()
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([white(0.45), white(0.05)]), start: CGPoint(x: 0, y: 0),
        end: CGPoint(x: 0, y: 1000), options: [])
    ctx.restoreGState()

    let bottle = bottlePath()
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -tile * 0.026), blur: tile * 0.06,
                  color: rgb(0, 0, 0, 0.35))
    ctx.addPath(bottle)
    ctx.setFillColor(white(0.16))
    ctx.fillPath()
    ctx.restoreGState()

    // Frosted glass, the wine, and a highlight streak.
    ctx.saveGState()
    ctx.addPath(bottle)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([white(0.30), white(0.10)]), start: CGPoint(x: 318, y: 0),
        end: CGPoint(x: 682, y: 0), options: [])
    let wine = CGMutablePath()
    wine.move(to: CGPoint(x: 338, y: 540))
    wine.addLine(to: CGPoint(x: 338, y: 808))
    wine.addArc(tangent1End: CGPoint(x: 338, y: 858), tangent2End: CGPoint(x: 388, y: 858), radius: 50)
    wine.addLine(to: CGPoint(x: 612, y: 858))
    wine.addArc(tangent1End: CGPoint(x: 662, y: 858), tangent2End: CGPoint(x: 662, y: 808), radius: 50)
    wine.addLine(to: CGPoint(x: 662, y: 540))
    wine.closeSubpath()
    ctx.saveGState()
    ctx.addPath(wine)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([wineTop, wineBottom]), start: CGPoint(x: 0, y: 540), end: CGPoint(x: 0, y: 858),
        options: [])
    ctx.setFillColor(rgb(255, 110, 140, 0.45))
    ctx.fill(CGRect(x: 338, y: 540, width: 324, height: 10))
    ctx.restoreGState()
    ctx.addPath(CGPath(roundedRect: CGRect(x: 352, y: 500, width: 26, height: 300),
                       cornerWidth: 13, cornerHeight: 13, transform: nil))
    ctx.setFillColor(white(0.38))
    ctx.fillPath()
    ctx.restoreGState()

    // A plain paper label with a thin border and two abstract lines of "text".
    let label = CGRect(x: 362, y: 606, width: 276, height: 176)
    let labelPath = CGPath(roundedRect: label, cornerWidth: 20, cornerHeight: 20, transform: nil)
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -tile * 0.006), blur: tile * 0.014,
                  color: rgb(0, 0, 0, 0.30))
    ctx.addPath(labelPath)
    ctx.setFillColor(rgb(246, 240, 236))
    ctx.fillPath()
    ctx.restoreGState()
    ctx.saveGState()
    ctx.addPath(labelPath)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([rgb(252, 249, 246), rgb(232, 224, 220)]), start: CGPoint(x: 0, y: label.minY),
        end: CGPoint(x: 0, y: label.maxY), options: [])
    ctx.restoreGState()
    ctx.addPath(CGPath(roundedRect: label.insetBy(dx: 16, dy: 16), cornerWidth: 10,
                       cornerHeight: 10, transform: nil))
    ctx.setLineWidth(5)
    ctx.setStrokeColor(rgb(132, 14, 46, 0.55))
    ctx.strokePath()
    ctx.addPath(CGPath(roundedRect: CGRect(x: 430, y: 660, width: 140, height: 24),
                       cornerWidth: 12, cornerHeight: 12, transform: nil))
    ctx.setFillColor(wineTop)
    ctx.fillPath()
    ctx.addPath(CGPath(roundedRect: CGRect(x: 450, y: 708, width: 100, height: 14),
                       cornerWidth: 7, cornerHeight: 7, transform: nil))
    ctx.setFillColor(rgb(132, 14, 46, 0.45))
    ctx.fillPath()

    // Glass rim of the bottle.
    ctx.saveGState()
    ctx.addPath(bottle)
    ctx.setLineWidth(14)
    ctx.setLineJoin(.round)
    ctx.replacePathWithStrokedPath()
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([white(0.98), white(0.45)]), start: CGPoint(x: 318, y: 190),
        end: CGPoint(x: 682, y: 878), options: [])
    ctx.restoreGState()

    // Capsule over the neck.
    let capsule = CGPath(roundedRect: CGRect(x: 440, y: 112, width: 120, height: 128),
                         cornerWidth: 26, cornerHeight: 26, transform: nil)
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -tile * 0.008), blur: tile * 0.018,
                  color: rgb(0, 0, 0, 0.28))
    ctx.addPath(capsule)
    ctx.setFillColor(capsuleBottom)
    ctx.fillPath()
    ctx.restoreGState()
    ctx.saveGState()
    ctx.addPath(capsule)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([capsuleTop, capsuleBottom]), start: CGPoint(x: 440, y: 0),
        end: CGPoint(x: 560, y: 0), options: [])
    ctx.setFillColor(rgb(0, 0, 0, 0.18))
    ctx.fill(CGRect(x: 440, y: 150, width: 120, height: 8))
    ctx.setFillColor(white(0.35))
    ctx.fill(CGRect(x: 458, y: 124, width: 12, height: 100))
    ctx.restoreGState()
    ctx.addPath(capsule)
    ctx.setLineWidth(6)
    ctx.setStrokeColor(white(0.35))
    ctx.strokePath()
}

/// The macOS menu bar glyph: black on transparent, for use as a template image.
/// Drawn in an 18-unit (point) square with y down.
func drawMenuBarGlyph(_ ctx: CGContext, size: CGFloat) {
    ctx.translateBy(x: 0, y: size)
    ctx.scaleBy(x: size / 18, y: -size / 18)
    // Shrink to about 14.5 points, the size of system menu bar icons.
    ctx.translateBy(x: 9, y: 9)
    ctx.scaleBy(x: 0.89, y: 0.89)
    ctx.translateBy(x: -9, y: -9)
    ctx.setFillColor(rgb(0, 0, 0))
    ctx.setStrokeColor(rgb(0, 0, 0))
    ctx.addPath(CGPath(roundedRect: CGRect(x: 7, y: 0.75, width: 4, height: 3),
                       cornerWidth: 0.8, cornerHeight: 0.8, transform: nil))
    ctx.fillPath()
    let outline = CGMutablePath()
    outline.move(to: CGPoint(x: 7.6, y: 3.75))
    outline.addLine(to: CGPoint(x: 7.6, y: 6))
    outline.addCurve(
        to: CGPoint(x: 4.85, y: 9.25), control1: CGPoint(x: 7.6, y: 7.5),
        control2: CGPoint(x: 4.85, y: 7))
    outline.addLine(to: CGPoint(x: 4.85, y: 14.75))
    outline.addArc(tangent1End: CGPoint(x: 4.85, y: 16.5), tangent2End: CGPoint(x: 6.6, y: 16.5),
                   radius: 1.75)
    outline.addLine(to: CGPoint(x: 11.4, y: 16.5))
    outline.addArc(tangent1End: CGPoint(x: 13.15, y: 16.5), tangent2End: CGPoint(x: 13.15, y: 14.75),
                   radius: 1.75)
    outline.addLine(to: CGPoint(x: 13.15, y: 9.25))
    outline.addCurve(
        to: CGPoint(x: 10.4, y: 6), control1: CGPoint(x: 13.15, y: 7),
        control2: CGPoint(x: 10.4, y: 7.5))
    outline.addLine(to: CGPoint(x: 10.4, y: 3.75))
    ctx.addPath(outline)
    ctx.setLineWidth(1.2)
    ctx.setLineJoin(.round)
    ctx.strokePath()
    let wine = CGMutablePath()
    wine.move(to: CGPoint(x: 6.2, y: 10.75))
    wine.addLine(to: CGPoint(x: 6.2, y: 14.15))
    wine.addArc(tangent1End: CGPoint(x: 6.2, y: 15.15), tangent2End: CGPoint(x: 7.2, y: 15.15), radius: 1)
    wine.addLine(to: CGPoint(x: 10.8, y: 15.15))
    wine.addArc(tangent1End: CGPoint(x: 11.8, y: 15.15), tangent2End: CGPoint(x: 11.8, y: 14.15), radius: 1)
    wine.addLine(to: CGPoint(x: 11.8, y: 10.75))
    wine.closeSubpath()
    ctx.addPath(wine)
    ctx.fillPath()
}

func render(_ size: Int, _ draw: (CGContext, CGFloat) -> Void) -> CGImage {
    let ctx = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: srgb,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    draw(ctx, CGFloat(size))
    return ctx.makeImage()!
}
func png(_ image: CGImage) -> Data {
    let data = NSMutableData()
    let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil)!
    CGImageDestinationAddImage(destination, image, nil)
    precondition(CGImageDestinationFinalize(destination))
    return data as Data
}
/// Windows icons fill nearly the whole square.
func windowsIcon(_ size: Int) -> CGImage {
    render(size) { drawIcon($0, size: $1, inset: ($1 * 0.03).rounded(), shadow: false) }
}
/// macOS icons sit on Apple's grid: an 824-point tile centered in 1024 points.
func macosIcon(_ size: Int) -> CGImage {
    render(size) { drawIcon($0, size: $1, inset: $1 * 100 / 1024, shadow: true) }
}
/// An ICO file holding PNG-compressed images.
func ico(_ sizes: [Int]) -> Data {
    let images = sizes.map { png(windowsIcon($0)) }
    var data = Data()
    func put16(_ v: Int) { data.append(contentsOf: [UInt8(v & 0xff), UInt8(v >> 8 & 0xff)]) }
    func put32(_ v: Int) { put16(v & 0xffff); put16(v >> 16) }
    put16(0)
    put16(1)
    put16(sizes.count)
    var offset = 6 + 16 * sizes.count
    for (size, image) in zip(sizes, images) {
        data.append(contentsOf: [UInt8(size % 256), UInt8(size % 256), 0, 0])
        put16(1)
        put16(32)
        put32(image.count)
        put32(offset)
        offset += image.count
    }
    images.forEach { data.append($0) }
    return data
}

let assets = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("assets")
func write(_ name: String, _ data: Data) {
    try! data.write(to: assets.appendingPathComponent(name))
    print("wrote assets/\(name)")
}
write("porter-icon.png", png(windowsIcon(1024)))
write("porter-32.png", png(windowsIcon(32)))
write("porter-64.png", png(windowsIcon(64)))
write("porter.ico", ico([16, 32, 48, 64, 128, 256]))
write("porter-macos.png", png(macosIcon(512)))
// Finder and Launch Services use a multi-resolution ICNS from the app bundle.
let iconset = FileManager.default.temporaryDirectory
    .appendingPathComponent("porter-\(UUID().uuidString).iconset")
try! FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: false)
defer { try? FileManager.default.removeItem(at: iconset) }
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let suffix = scale == 2 ? "@2x" : ""
        let file = iconset.appendingPathComponent("icon_\(size)x\(size)\(suffix).png")
        try! png(macosIcon(size * scale)).write(to: file)
    }
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset.path, "-o", assets.appendingPathComponent("porter.icns").path]
try! iconutil.run()
iconutil.waitUntilExit()
precondition(iconutil.terminationStatus == 0, "iconutil failed")
print("wrote assets/porter.icns")
// 18 points at 2x, the height tray-icon gives menu bar images.
write("porter-menubar.png", png(render(36) { drawMenuBarGlyph($0, size: $1) }))
