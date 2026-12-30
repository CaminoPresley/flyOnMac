// Prints how different part of a screenshot is from an expected picture: 0 is
// identical and 255 is opposite. Used by setup-test.sh.
// Usage: swift tools/compare.swift <screenshot> <expected> <left> <top>
import CoreGraphics
import Foundation
import ImageIO

func pixels(_ path: String) -> (width: Int, height: Int, data: [UInt8]) {
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
        let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { fatalError("Could not read \(path)") }
    let (width, height) = (image.width, image.height)
    var data = [UInt8](repeating: 0, count: width * height * 4)
    data.withUnsafeMutableBytes { buffer in
        // Using the picture's own colors means they aren't converted.
        let context = CGContext(
            data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: image.colorSpace ?? CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        guard let context else { fatalError("Could not draw \(path)") }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    }
    return (width, height, data)
}

let arguments = CommandLine.arguments
let screen = pixels(arguments[1])
let expected = pixels(arguments[2])
let (left, top) = (Int(arguments[3])!, Int(arguments[4])!)
let edge = 15  // The window has rounded corners.
var (total, count) = (0, 0)
for y in edge..<(expected.height - edge) {
    for x in edge..<(expected.width - edge) {
        let a = ((y + top) * screen.width + x + left) * 4
        let b = (y * expected.width + x) * 4
        for color in 0..<3 {
            total += abs(Int(screen.data[a + color]) - Int(expected.data[b + color]))
            count += 1
        }
    }
}
print(total / count)
