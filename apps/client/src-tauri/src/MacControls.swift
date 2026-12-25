import CoreGraphics
import Foundation
import LocalAuthentication
import UserNotifications

// The Rust caller runs this on a blocking worker, never the main queue.
@_cdecl("emayl_mac_action")
public func emaylMacAction(_ action: Int32, _ sound: Int32, _ start: Int32, _ end: Int32) -> Int32 {
    let semaphore = DispatchSemaphore(value: 0)
    final class Response: @unchecked Sendable { var ok = false }
    let result = Response()
    let finish: @Sendable (Bool) -> Void = { ok in
        result.ok = ok
        semaphore.signal()
    }
    if action == 0 {
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { return 0 }
        context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Access your mail in OpenMayl") { ok, _ in finish(ok) }
        if semaphore.wait(timeout: .now() + 90) == .timedOut { context.invalidate(); return 0 }
        return result.ok ? 1 : 0
    }
    if action == 5 {
        // The Mac's login window / lock screen is up.
        let session = CGSessionCopyCurrentDictionary() as? [String: Any]
        return (session?["CGSSessionScreenIsLocked"] as? Bool) == true ? 1 : 0
    }
    if action == 6 {
        // Local hour 0...23, offset by one so 0 means unknown.
        return Int32(Calendar.current.component(.hour, from: Date())) + 1
    }
    guard Bundle.main.bundleIdentifier != nil else { return 0 }
    let center = UNUserNotificationCenter.current()
    if action == 1 {
        center.requestAuthorization(options: [.alert, .sound]) { ok, _ in finish(ok) }
    } else if action == 2 {
        center.getNotificationSettings { settings in finish(settings.authorizationStatus == .authorized) }
    } else {
        let hour = Int32(Calendar.current.component(.hour, from: Date()))
        if start < end ? (hour >= start && hour < end) : (start > end && (hour >= start || hour < end)) { return 0 }
        let content = UNMutableNotificationContent()
        content.title = "OpenMayl"
        content.body = action == 3 ? "Notifications are working." : "You have new mail."
        if sound == 1 { content.sound = .default }
        center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)) { error in finish(error == nil) }
    }
    guard semaphore.wait(timeout: .now() + 60) == .success else { return 0 }
    return result.ok ? 1 : 0
}

// Delivers a new-mail notification with caller-chosen text. The Rust caller
// owns both C strings for the duration of the call; they are copied here.
@_cdecl("emayl_mac_notify")
public func emaylMacNotify(_ sound: Int32, _ title: UnsafePointer<CChar>?, _ body: UnsafePointer<CChar>?) -> Int32 {
    guard Bundle.main.bundleIdentifier != nil, let title, let body else { return 0 }
    let semaphore = DispatchSemaphore(value: 0)
    final class Response: @unchecked Sendable { var ok = false }
    let result = Response()
    let content = UNMutableNotificationContent()
    content.title = String(cString: title)
    content.body = String(cString: body)
    if sound == 1 { content.sound = .default }
    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)) { error in
        result.ok = error == nil
        semaphore.signal()
    }
    guard semaphore.wait(timeout: .now() + 60) == .success else { return 0 }
    return result.ok ? 1 : 0
}
