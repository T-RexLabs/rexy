import AppKit

let directory = URL(fileURLWithPath: CommandLine.arguments[1])
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = size * scale
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
                                      bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                      isPlanar: false, colorSpaceName: .deviceRGB,
                                      bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: image)!.cgContext
        let unit = CGFloat(pixels) / 32
        context.translateBy(x: 0, y: CGFloat(pixels))
        context.scaleBy(x: unit, y: -unit)
        context.addPath(RoundedRectangle(cornerRadius: 6, style: .continuous)
            .path(in: CGRect(x: 2, y: 2, width: 28, height: 28)).cgPath)
        context.clip()
        let colors = [NSColor(FlightDeck.composer).cgColor, NSColor(FlightDeck.background).cgColor]
        let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors as CFArray, locations: nil)!
        context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 12, y: 32), options: [.drawsAfterEndLocation])
        context.setFillColor(NSColor(FlightDeck.accent).cgColor)
        context.addPath(RexyMark().path(in: CGRect(x: 6, y: 8, width: 20, height: 50 / 3)).cgPath)
        context.fillPath(using: .evenOdd)
        let name = "icon_\(size)x\(size)" + (scale == 2 ? "@2x" : "") + ".png"
        try image.representation(using: .png, properties: [:])!.write(to: directory.appendingPathComponent(name))
    }
}
