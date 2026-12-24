// foreshell's bridge to Apple's on-device model, through the public FoundationModels framework.
//
//   helper --check     prints: ready | off | unsupported | downloading | unknown
//   helper             one JSON request per line on stdin, one JSON reply per line on stdout:
//                      {"system": "...", "prompt": "...", "max_tokens": 48} -> {"text": "..."} or {"error": "..."}
//
// It has no network or file access of its own, and exits when its input closes.
import Foundation
import FoundationModels

struct Request: Decodable {
    let system: String
    let prompt: String
    let max_tokens: Int
}

func state() -> String {
    switch SystemLanguageModel.default.availability {
    case .available: return "ready"
    case .unavailable(.appleIntelligenceNotEnabled): return "off"
    case .unavailable(.deviceNotEligible): return "unsupported"
    case .unavailable(.modelNotReady): return "downloading"
    default: return "unknown"
    }
}

func reply(_ object: [String: String]) {
    guard var data = try? JSONSerialization.data(withJSONObject: object) else { return }
    data.append(0x0A)
    FileHandle.standardOutput.write(data)
}

@main
struct Helper {
    static func main() async {
        if CommandLine.arguments.contains("--check") {
            print(state())
            return
        }
        while let line = readLine() {
            guard let request = try? JSONDecoder().decode(Request.self, from: Data(line.utf8)) else {
                reply(["error": "bad request"])
                continue
            }
            do {
                // A new session each time: suggestions must not depend on earlier questions.
                let session = LanguageModelSession(instructions: request.system)
                let options = GenerationOptions(sampling: .greedy, maximumResponseTokens: request.max_tokens)
                reply(["text": try await session.respond(to: request.prompt, options: options).content])
            } catch {
                reply(["error": String(describing: error)])
            }
        }
    }
}
