import Vision
import XCTest

@MainActor
final class Actions: XCTestCase {
    struct Step: Decodable {
        let action: String
        let text: String?
        let x: CGFloat?
        let y: CGFloat?
        let timeout: TimeInterval?
        let language: String?
    }

    private var environment: [String: String] { ProcessInfo.processInfo.environment }

    func testPlan() throws {
        continueAfterFailure = false
        let bundle = try XCTUnwrap(environment["MOBILE_QA_BUNDLE"])
        let json = try XCTUnwrap(environment["MOBILE_QA_PLAN"], "Run through simulator.py")
        let plan = try JSONDecoder().decode([Step].self, from: Data(json.utf8))
        XCTAssertFalse(plan.isEmpty)
        let app = XCUIApplication(bundleIdentifier: bundle)
        for (index, step) in plan.enumerated() {
            try XCTContext.runActivity(named: "\(index + 1): \(step.action)") { _ in
                switch step.action {
                case "launch":
                    if let language = step.language {
                        app.launchArguments = ["-AppleLanguages", "(\(language))"]
                    }
                    app.launch()
                case "activate": app.activate()
                case "terminate": app.terminate()
                case "home": XCUIDevice.shared.press(.home)
                case "portrait": XCUIDevice.shared.orientation = .portrait
                case "landscape": XCUIDevice.shared.orientation = .landscapeLeft
                case "swipeUp": app.swipeUp()
                case "swipeDown": app.swipeDown()
                case "edgeBack", "cancelBack":
                    let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.005, dy: 0.5))
                    let end = app.coordinate(withNormalizedOffset: CGVector(dx: step.action == "edgeBack" ? 0.8 : 0.18, dy: 0.5))
                    start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.2)
                case "type": app.typeText(try XCTUnwrap(step.text))
                case "address": app.typeText(try XCTUnwrap(environment["MOBILE_QA_ADDRESS"]))
                case "code": app.typeText(try XCTUnwrap(environment["MOBILE_QA_CODE"]))
                case "expect", "tap":
                    let text = try XCTUnwrap(step.text)
                    let point = try find(text, timeout: step.timeout ?? 12, stable: step.action == "tap")
                    if step.action == "tap" {
                        app.coordinate(withNormalizedOffset: CGVector(dx: point.x, dy: point.y)).tap()
                    }
                case "absent":
                    let text = try XCTUnwrap(step.text)
                    let end = Date().addingTimeInterval(step.timeout ?? 1)
                    repeat {
                        XCTAssertNil(try match(text), "Unexpected text on screen: \(text)")
                        RunLoop.current.run(until: Date().addingTimeInterval(0.15))
                    } while Date() < end
                case "point", "hold":
                    let x = try XCTUnwrap(step.x)
                    let y = try XCTUnwrap(step.y)
                    XCTAssertTrue((0...1).contains(x) && (0...1).contains(y))
                    let target = app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y))
                    if step.action == "hold" {
                        target.press(forDuration: 0.75)
                    } else {
                        target.tap()
                    }
                case "capture":
                    let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
                    attachment.name = try XCTUnwrap(step.text)
                    attachment.lifetime = .keepAlways
                    add(attachment)
                default: XCTFail("Unknown action: \(step.action)")
                }
            }
        }
    }

    private func match(_ text: String) throws -> CGPoint? {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.recognitionLanguages = ["en-US"]
        request.usesLanguageCorrection = false
        let image = try XCTUnwrap(XCUIScreen.main.screenshot().image.cgImage)
        // XCTest can return portrait pixel storage even when the app is landscape.
        let orientation: CGImagePropertyOrientation
        switch XCUIDevice.shared.orientation {
        case .landscapeLeft where image.height > image.width: orientation = .left
        case .landscapeRight where image.height > image.width: orientation = .right
        default: orientation = .up
        }
        try VNImageRequestHandler(cgImage: image, orientation: orientation).perform([request])
        let needle = text.filter { !$0.isWhitespace }.lowercased()
        XCTAssertFalse(needle.isEmpty)
        var matches: [(CGPoint, Int)] = []
        for item in request.results ?? [] {
            guard let candidate = item.topCandidates(1).first else { continue }
            let original = candidate.string
            let indices = original.indices.filter { !original[$0].isWhitespace }
            let normalized = String(indices.map { original[$0] })
            guard let range = normalized.range(of: needle, options: .caseInsensitive) else { continue }
            let lo = normalized.distance(from: normalized.startIndex, to: range.lowerBound)
            let hi = normalized.distance(from: normalized.startIndex, to: range.upperBound)
            let selection = indices[lo]..<original.index(after: indices[hi - 1])
            let box = try candidate.boundingBox(for: selection)?.boundingBox ?? item.boundingBox
            matches.append((CGPoint(x: box.midX, y: 1 - box.midY), indices.count))
        }
        return matches.min(by: { $0.1 < $1.1 })?.0
    }

    private func find(_ text: String, timeout: TimeInterval, stable: Bool) throws -> CGPoint {
        let end = Date().addingTimeInterval(timeout)
        var previous: CGPoint?
        repeat {
            let current = try match(text)
            if let point = current, !stable || previous.map({
                abs($0.x - point.x) < 0.004 && abs($0.y - point.y) < 0.004
            }) == true {
                return point
            }
            previous = current
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        } while Date() < end
        return try XCTUnwrap(nil as CGPoint?, "Not visible: \(text)")
    }
}
