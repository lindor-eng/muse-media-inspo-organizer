// Prints the id of the first proper window this program shows, and when, in milliseconds since 1970.
import CoreGraphics
import Foundation

let pid = Int(CommandLine.arguments[1])!
let end = Date().addingTimeInterval(30)
while Date() < end {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    for window in windows where window[kCGWindowOwnerPID as String] as? Int == pid && window[kCGWindowLayer as String] as? Int == 0 {
        let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
        if bounds["Width"] ?? 0 > 600, window[kCGWindowAlpha as String] as? Double ?? 0 > 0 {
            print(window[kCGWindowNumber as String]!, Int(Date().timeIntervalSince1970 * 1000))
            exit(0)
        }
    }
    usleep(5000)
}
exit(1)
