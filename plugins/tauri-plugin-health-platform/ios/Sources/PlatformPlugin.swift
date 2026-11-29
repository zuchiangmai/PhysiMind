import Foundation
import Security
import SwiftRs
import Tauri
import UIKit
import WebKit

class IdArgs: Decodable {
  let id: String
}

class ShareArgs: Decodable {
  let path: String
}

class StoreArgs: Decodable {
  let id: String
  let value: String
}

/// Native services for the mobile shell. Keys: Keychain generic passwords, this device only, readable after first
/// unlock, never in backups. Keep `service` unchanged: existing keys are stored under it.
class PlatformPlugin: Plugin {
  /// The page lays itself out over the whole screen (viewport-fit=cover) and keeps clear of the notch and the home
  /// indicator with env(safe-area-inset-*). The web view's scroll view must not inset it for the safe area too:
  /// UIKit's adjustment (62 + 34 pt on an iPhone 17 Pro Max) is counted twice, and once WebKit recomputes the visible
  /// area (the keyboard or the scanner closing) the page's viewport ends that much short of the screen's bottom.
  public override func load(webview: WKWebView) {
    webview.scrollView.contentInsetAdjustmentBehavior = .never
  }
  private let service = "com.zuchiangmai.health.root-key"

  @objc public func keyLoad(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(IdArgs.self)
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: args.id,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    switch status {
    case errSecSuccess:
      let value = (item as? Data).flatMap { String(data: $0, encoding: .utf8) }
      invoke.resolve(["value": value])
    case errSecItemNotFound:
      invoke.resolve(["value": nil])
    default:
      invoke.reject("keychain read failed (\(status))")
    }
  }

  @objc public func keyStore(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(StoreArgs.self)
    let attrs: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: args.id,
      kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
      kSecValueData as String: Data(args.value.utf8),
    ]
    let status = SecItemAdd(attrs as CFDictionary, nil)
    if status == errSecSuccess {
      invoke.resolve()
    } else {
      invoke.reject("keychain write failed (\(status))")
    }
  }

  @objc public func keyDelete(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(IdArgs.self)
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: args.id,
    ]
    let status = SecItemDelete(query as CFDictionary)
    if status == errSecSuccess || status == errSecItemNotFound {
      invoke.resolve()
    } else {
      invoke.reject("keychain delete failed (\(status))")
    }
  }
}

extension PlatformPlugin {
  /// The system share sheet for a file the app wrote (exports, backups).
  @objc public func share(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(ShareArgs.self)
    let url = URL(fileURLWithPath: args.path)
    DispatchQueue.main.async {
      guard var vc = self.manager.viewController else {
        invoke.reject("no window to share from")
        return
      }
      // from whatever is on top: iOS ignores a second presentation from the same one
      while let top = vc.presentedViewController { vc = top }
      let sheet = UIActivityViewController(activityItems: [url], applicationActivities: nil)
      // iPad only: there the sheet is a popover and needs an anchor (the middle, no arrow). On an iPhone it stays the
      // system's sheet from the bottom: recent iOS honours a popover anchor there too and drew a narrow, clipped one.
      if vc.traitCollection.userInterfaceIdiom == .pad, let pop = sheet.popoverPresentationController {
        pop.sourceView = vc.view
        pop.sourceRect = CGRect(x: vc.view.bounds.midX, y: vc.view.bounds.midY, width: 0, height: 0)
        pop.permittedArrowDirections = []
      }
      vc.present(sheet, animated: true)
      invoke.resolve()
    }
  }

  /// Keeps a directory out of iCloud backup and device-to-device migration: the data's key is this device's only
  /// (ThisDeviceOnly), so a copy elsewhere could not be opened, and the OCR models would only use up the quota.
  @objc public func excludeFromBackup(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(PathArgs.self)
    var url = URL(fileURLWithPath: args.path, isDirectory: true)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    do {
      try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
      try url.setResourceValues(values)
      invoke.resolve()
    } catch {
      invoke.reject(error.localizedDescription)
    }
  }
}

extension PlatformPlugin {
  /// A yes/no question the runtime worded (opening the agent interface); resolves with the answer.
  @objc public func confirm(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(ConfirmArgs.self)
    DispatchQueue.main.async {
      guard var vc = self.manager.viewController else {
        invoke.reject("no window to ask from")
        return
      }
      // from whatever is on top (a sheet, the scanner): iOS ignores a second presentation from the same one
      while let top = vc.presentedViewController { vc = top }
      if vc.isBeingDismissed || vc is UIAlertController {
        invoke.reject("another question is open")
        return
      }
      let alert = UIAlertController(title: args.title, message: args.message, preferredStyle: .alert)
      alert.addAction(UIAlertAction(title: args.cancel, style: .cancel) { _ in invoke.resolve(["ok": false]) })
      alert.addAction(UIAlertAction(title: args.ok, style: .default) { _ in invoke.resolve(["ok": true]) })
      vc.present(alert, animated: true)
    }
  }

  /// Keeps the screen on while agents may read (the app must stay in the foreground to answer them).
  @objc public func keepAwake(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(AwakeArgs.self)
    DispatchQueue.main.async {
      UIApplication.shared.isIdleTimerDisabled = args.on
      invoke.resolve()
    }
  }
}

extension PlatformPlugin {
  /// A secret on the clipboard (an agent's prompt): it may reach the person's own Mac through Universal Clipboard,
  /// where the agent runs, and is gone after 10 minutes.
  @objc public func copySecret(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(SecretArgs.self)
    DispatchQueue.main.async {
      UIPasteboard.general.setItems(
        [["public.utf8-plain-text": args.text]],
        options: [.expirationDate: Date().addingTimeInterval(600)])
      invoke.resolve()
    }
  }
}

class SecretArgs: Decodable {
  let text: String
}

class ConfirmArgs: Decodable {
  let title: String
  let message: String
  let ok: String
  let cancel: String
}

class AwakeArgs: Decodable {
  let on: Bool
}

@_cdecl("init_plugin_health_platform")
func initPlugin() -> Plugin {
  return PlatformPlugin()
}

class PathArgs: Decodable {
  let path: String
}
