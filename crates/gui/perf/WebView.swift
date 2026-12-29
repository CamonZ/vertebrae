import Cocoa
import WebKit

// Dedicated test host: the same native WKWebView engine used by macOS Tauri.
// It loads only the local production-built fixture and never connects to Sacrum.
class Host: NSObject, NSApplicationDelegate, WKScriptMessageHandlerWithReply {
    var window: NSWindow!
    var webview: WKWebView!
    // Replies with the physical footprint of the page's web process, in bytes.
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage, replyHandler: @escaping (Any?, String?) -> Void) {
        guard let pid = webview.value(forKey: "_webProcessIdentifier") as? Int32 else { return replyHandler(nil, "no web process") }
        var usage = rusage_info_v4()
        let failed = withUnsafeMutablePointer(to: &usage) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        replyHandler(failed == 0 ? NSNumber(value: usage.ri_phys_footprint) : nil, failed == 0 ? nil : "rusage failed")
    }
    @objc func reload() { webview.reload() }
    func applicationDidFinishLaunching(_ notification: Notification) {
        window = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 1200, height: 850), styleMask: [.titled, .closable, .resizable, .miniaturizable], backing: .buffered, defer: false)
        window.title = "Vertebrae WKWebView Verification"
        let configuration = WKWebViewConfiguration()
        configuration.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "memory")
        webview = WKWebView(frame: window.contentView!.bounds, configuration: configuration)
        webview.autoresizingMask = [.width, .height]
        window.contentView!.addSubview(webview)
        // An optional first argument selects another fixture URL.
        let fixture = CommandLine.arguments.dropFirst().first ?? "http://127.0.0.1:18420/perf/markdown-streaming.html"
        webview.load(URLRequest(url: URL(string: fixture)!))
        let menu = NSMenu()
        let appItem = NSMenuItem()
        menu.addItem(appItem)
        let actions = NSMenu()
        let reloadItem = NSMenuItem(title: "Reload fixture", action: #selector(reload), keyEquivalent: "r")
        reloadItem.target = self
        actions.addItem(reloadItem)
        actions.addItem(NSMenuItem(title: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        appItem.submenu = actions
        NSApp.mainMenu = menu
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
}
let app = NSApplication.shared
let host = Host()
app.delegate = host
app.setActivationPolicy(.regular)
app.run()
