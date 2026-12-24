import Foundation
import FoundationModels

@_cdecl("emayl_apple_status")
public func appleStatus() -> Int32 {
    guard #available(macOS 26, *) else { return 1 }
    switch SystemLanguageModel.default.availability {
    case .available: return 0
    case .unavailable(.deviceNotEligible): return 1
    case .unavailable(.appleIntelligenceNotEnabled): return 2
    case .unavailable(.modelNotReady): return 3
    default: return 4
    }
}

public typealias Completion = @convention(c) (UInt, Int32, UnsafePointer<CChar>?) -> Void

@_cdecl("emayl_apple_prewarm")
public func prewarm(_ instructions: UnsafePointer<CChar>) {
    guard #available(macOS 26, *) else { return }
    guard appleStatus() == 0 else { return }
    let rules = String(cString: instructions)
    // Warm the shared on-device model without a conversation: this session is
    // discarded, so no context can leak into a later request.
    Task.detached {
        let model = SystemLanguageModel(guardrails: .permissiveContentTransformations)
        let session = LanguageModelSession(model: model, instructions: rules)
        session.prewarm()
    }
}

@_cdecl("emayl_apple_generate")
public func generate(_ instructions: UnsafePointer<CChar>, _ input: UnsafePointer<CChar>,
                     _ token: UInt, _ finish: @escaping Completion) {
    guard #available(macOS 26, *) else { finish(token, 1, nil); return }
    let status = appleStatus()
    guard status == 0 else { finish(token, status, nil); return }
    let rules = String(cString: instructions)
    let prompt = String(cString: input)
    Task.detached {
        do {
            // Replying to an email is a transformation of text the user already has.
            // The default input guardrail refuses some ordinary marketing mail
            // ("claim your free listing" calls to action); the permissive setting is
            // Apple's documented mode for rewriting/summarising user content.
            let model = SystemLanguageModel(guardrails: .permissiveContentTransformations)
            let session = LanguageModelSession(model: model, instructions: rules)
            let response = try await session.respond(to: prompt)
            response.content.withCString { finish(token, 0, $0) }
        } catch {
            // Codes mirror `message()` in apple.rs. Which error type the runtime
            // throws differs by macOS release (`GenerationError` on 26, the newer
            // `LanguageModelError` on 27), so map by case name instead of by type.
            // The detail sent to Rust is only the type and case name: never prompt
            // text or the model's own words.
            let name = caseName(error)
            let code: Int32
            switch name {
            case "exceededContextWindowSize", "contextSizeExceeded": code = 5
            case "guardrailViolation": code = 6
            case "unsupportedLanguageOrLocale": code = 7
            case "rateLimited": code = 10
            case "concurrentRequests": code = 11
            case "assetsUnavailable": code = 12
            case "refusal": code = 13
            case "timeout": code = 14
            default: code = 4
            }
            "\(type(of: error)).\(name)".withCString { finish(token, code, $0) }
        }
    }
}

/// The enum case name of an error (`rateLimited`), without associated values
/// (which can carry prompt text). `String(describing:)` is used only for payload-free cases.
private func caseName(_ error: Error) -> String {
    if let label = Mirror(reflecting: error).children.first?.label { return label }
    // Cases without a payload (`concurrentRequests`) have no Mirror children; their
    // description is the bare case name. Anything else (a sentence) is not trusted.
    let plain = String(describing: error)
    if !plain.isEmpty, plain.count <= 40, plain.allSatisfy({ $0.isLetter || $0.isNumber }) { return plain }
    let ns = error as NSError
    return "\(ns.domain)#\(ns.code)"
}
