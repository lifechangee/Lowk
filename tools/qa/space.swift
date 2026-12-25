import CoreGraphics
import Foundation

@_silgen_name("CGSMainConnectionID") func CGSMainConnectionID() -> Int32
@_silgen_name("CGSCopySpacesForWindows") func CGSCopySpacesForWindows(_ connection: Int32, _ mask: Int32, _ windows: CFArray) -> Unmanaged<CFArray>?
@_silgen_name("CGSSpaceGetType") func CGSSpaceGetType(_ connection: Int32, _ space: UInt64) -> Int32

let fullScreenSpace: Int32 = 4
let allSpaces: Int32 = 7
guard CommandLine.arguments.count == 2, let pid = Int(CommandLine.arguments[1]) else { exit(2) }
let onScreen = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
let windows = onScreen.compactMap { info -> (id: Int, bounds: CGRect)? in
    guard info[kCGWindowOwnerPID as String] as? Int == pid, info[kCGWindowLayer as String] as? Int == 0,
          let id = info[kCGWindowNumber as String] as? Int,
          let dictionary = info[kCGWindowBounds as String] as? NSDictionary,
          let bounds = CGRect(dictionaryRepresentation: dictionary) else { return nil }
    return (id, bounds)
}
guard let window = windows.max(by: { $0.bounds.width * $0.bounds.height < $1.bounds.width * $1.bounds.height }) else { exit(3) }
let connection = CGSMainConnectionID()
let spaces = CGSCopySpacesForWindows(connection, allSpaces, [window.id] as CFArray)?.takeRetainedValue() as? [UInt64] ?? []
let fullscreen = spaces.contains { CGSSpaceGetType(connection, $0) == fullScreenSpace }
let b = window.bounds
print("{\"fullscreen\":\(fullscreen),\"x\":\(b.minX),\"y\":\(b.minY),\"w\":\(b.width),\"h\":\(b.height)}")
