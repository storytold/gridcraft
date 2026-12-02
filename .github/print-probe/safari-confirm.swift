import AppKit
import CoreGraphics
import Vision

let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.recognitionLanguages = ["en-US"]
try VNImageRequestHandler(url: URL(fileURLWithPath: CommandLine.arguments[1])).perform([request])
let observations = request.results ?? []

guard let prompt = observations.first(where: { observation in
    observation.topCandidates(1).first?.string.lowercased().hasPrefix("this webpage is trying to print.") == true
}) else {
    print("no-webpage-confirmation")
    exit(0)
}

let buttons = try observations.compactMap { observation -> CGRect? in
    guard let candidate = observation.topCandidates(1).first,
          let range = candidate.string.range(of: #"\bPrint$"#, options: .regularExpression),
          let box = try candidate.boundingBox(for: range)?.boundingBox else { return nil }
    return box
}.filter { box in
    box.midX > prompt.boundingBox.midX && box.midY < prompt.boundingBox.minY
        && prompt.boundingBox.minY - box.midY < 0.16
}
guard buttons.count == 1, let button = buttons.first else {
    print("found-webpage-confirmation-without-one-print-button")
    exit(0)
}
guard NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.Safari" else {
    print("webpage-confirmation-safari-not-frontmost")
    exit(0)
}
guard CGPreflightPostEventAccess() else {
    print("webpage-confirmation-event-access-denied")
    exit(0)
}

let screen = CGDisplayBounds(CGMainDisplayID())
let click = CGPoint(x: screen.minX + button.midX * screen.width, y: screen.minY + (1 - button.midY) * screen.height)
guard let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: click, mouseButton: .left),
      let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: click, mouseButton: .left) else {
    print("webpage-confirmation-event-creation-failed")
    exit(0)
}
down.post(tap: .cghidEventTap)
up.post(tap: .cghidEventTap)
print("confirmed-webpage")
