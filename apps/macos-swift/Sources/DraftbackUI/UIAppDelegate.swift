import AppKit
import SwiftUI

@main
enum DraftbackUILauncher {
    static func main() {
        let app = NSApplication.shared
        let delegate = UIAppDelegate()
        app.delegate = delegate
        app.run()
    }
}

final class UIAppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var model: DraftbackModel!
    private var window: NSWindow?
    private var ownsMenuBar = false

    @objc func applicationDidFinishLaunching(_ notification: Notification) {
        let args = CommandLine.arguments
        let socketPath = argValue("--socket", in: args) ?? defaultSocketPath()
        let tabStr = argValue("--tab", in: args) ?? "drafts"
        let initialTab = AppTab(rawValue: tabStr) ?? .drafts

        model = DraftbackModel(socketPath: socketPath)
        syncHelperActivationPolicy(showDockIcon: model.settings.show_dock_icon)
        model.onShowDockIconChange = { [weak self] showDock in
            self?.syncHelperActivationPolicy(showDockIcon: showDock)
        }
        setupMainMenu()
        setupActivationObserver()
        setupCommandObserver()
        setupFocusObserver()
        openWindow(tab: initialTab)
    }

    private func syncHelperActivationPolicy(showDockIcon: Bool) {
        // If the daemon shows the Dock icon, it keeps a stable Dock tile and
        // owns the menu bar; the helper then stays accessory to avoid a second
        // Dock icon. If Show Dock icon is off, the helper takes over as regular
        // while its window is open (providing Dock tile + menu bar until exit).
        let regular = !showDockIcon
        ownsMenuBar = regular
        if let iconURL = resolveProjectAsset("128x128@2x.png"),
           let appIcon = NSImage(contentsOf: iconURL) {
            NSApp.applicationIconImage = appIcon
        }
        let target: NSApplication.ActivationPolicy = regular ? .regular : .accessory
        if NSApp.activationPolicy() != target {
            NSApp.setActivationPolicy(target)
        }
        if regular {
            NSApp.activate(ignoringOtherApps: true)
        }
    }

    private func setupCommandObserver() {
        DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name("com.draftback.ui.command"),
            object: nil,
            queue: .main
        ) { [weak self] note in
            let command = note.userInfo?["command"] as? String
            let selectorName = note.userInfo?["selector"] as? String
            Task { @MainActor [weak self] in
                guard let self else { return }
                switch command {
                case "selector":
                    if let selectorName {
                        _ = NSApp.sendAction(Selector(selectorName), to: nil, from: nil)
                    }
                case "close":
                    self.closeWindow()
                case "minimize":
                    self.window?.performMiniaturize(nil)
                case "zoom":
                    self.window?.performZoom(nil)
                case "bringToFront":
                    self.activateWindow()
                default:
                    break
                }
            }
        }
    }

    private func setupFocusObserver() {
        NotificationCenter.default.addObserver(
            forName: Notification.Name("com.draftback.ui.refocus"),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.activateWindow()
            }
        }
    }

    private func activateWindow() {
        guard let win = window, win.isVisible else { return }
        if win.isMiniaturized {
            win.deminiaturize(nil)
        }
        NSApp.activate(ignoringOtherApps: true)
        win.makeKeyAndOrderFront(nil)
    }

    private func ensureKeyWindow() {
        guard let win = window, win.isVisible, !win.isMiniaturized else { return }
        if win.attachedSheet == nil, !win.isKeyWindow {
            win.makeKeyAndOrderFront(nil)
        }
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        ensureKeyWindow()
    }

    func windowDidResignKey(_ notification: Notification) {
        guard NSApp.isActive else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, NSApp.isActive else { return }
            self.ensureKeyWindow()
        }
    }

    private func setupActivationObserver() {
        DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name("com.draftback.ui.activate"),
            object: nil,
            queue: .main
        ) { [weak self] note in
            let tabName = note.userInfo?["tab"] as? String
            Task { @MainActor [weak self] in
                guard let self else { return }
                if let tabName, let tab = AppTab(rawValue: tabName) {
                    self.model.activeTab = tab
                }
                self.window?.deminiaturize(nil)
                self.window?.makeKeyAndOrderFront(nil)
                NSApp.activate(ignoringOtherApps: true)
            }
        }
    }

    @objc func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        activateWindow()
        return true
    }

    private func argValue(_ flag: String, in args: [String]) -> String? {
        guard let idx = args.firstIndex(of: flag), idx + 1 < args.count else { return nil }
        return args[idx + 1]
    }

    private func defaultSocketPath() -> String {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/com.draftback.draftback/ipc.sock")
            .path
    }

    private func setupMainMenu() {
        let mainMenu = NSMenu()

        let appMenuItem = NSMenuItem()
        mainMenu.addItem(appMenuItem)
        let appMenu = NSMenu(title: "Draftback")

        let aboutItem = NSMenuItem(
            title: "About Draftback",
            action: #selector(menuOpenAbout),
            keyEquivalent: ""
        )
        aboutItem.target = self
        appMenu.addItem(aboutItem)
        appMenu.addItem(.separator())

        let settingsItem = NSMenuItem(
            title: "Settings…",
            action: #selector(menuOpenSettings),
            keyEquivalent: ","
        )
        settingsItem.target = self
        appMenu.addItem(settingsItem)
        appMenu.addItem(.separator())

        let hideItem = NSMenuItem(
            title: "Hide Draftback",
            action: #selector(NSApplication.hide(_:)),
            keyEquivalent: "h"
        )
        appMenu.addItem(hideItem)
        let hideOthersItem = NSMenuItem(
            title: "Hide Others",
            action: #selector(NSApplication.hideOtherApplications(_:)),
            keyEquivalent: "h"
        )
        hideOthersItem.keyEquivalentModifierMask = [.command, .option]
        appMenu.addItem(hideOthersItem)
        appMenu.addItem(NSMenuItem(
            title: "Show All",
            action: #selector(NSApplication.unhideAllApplications(_:)),
            keyEquivalent: ""
        ))
        appMenu.addItem(.separator())

        let quitItem = NSMenuItem(
            title: "Quit Draftback",
            action: #selector(menuQuitAll),
            keyEquivalent: "q"
        )
        quitItem.target = self
        appMenu.addItem(quitItem)
        appMenuItem.submenu = appMenu

        let fileMenuItem = NSMenuItem()
        mainMenu.addItem(fileMenuItem)
        let fileMenu = NSMenu(title: "File")
        let closeItem = NSMenuItem(
            title: "Close Window",
            action: #selector(menuCloseWindow),
            keyEquivalent: "w"
        )
        closeItem.target = self
        fileMenu.addItem(closeItem)
        fileMenuItem.submenu = fileMenu

        let editMenuItem = NSMenuItem()
        mainMenu.addItem(editMenuItem)
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(NSMenuItem(title: "Undo", action: Selector(("undo:")), keyEquivalent: "z"))
        editMenu.addItem(NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "Z"))
        editMenu.addItem(.separator())
        editMenu.addItem(NSMenuItem(title: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x"))
        editMenu.addItem(NSMenuItem(title: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c"))
        editMenu.addItem(NSMenuItem(title: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v"))
        editMenu.addItem(NSMenuItem(title: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a"))
        editMenuItem.submenu = editMenu

        let windowMenuItem = NSMenuItem()
        mainMenu.addItem(windowMenuItem)
        let windowMenu = NSMenu(title: "Window")
        windowMenu.addItem(NSMenuItem(title: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m"))
        windowMenu.addItem(NSMenuItem(title: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: ""))
        windowMenu.addItem(.separator())
        windowMenu.addItem(NSMenuItem(title: "Bring All to Front", action: #selector(NSApplication.arrangeInFront(_:)), keyEquivalent: ""))
        windowMenuItem.submenu = windowMenu
        NSApp.windowsMenu = windowMenu

        NSApp.mainMenu = mainMenu
    }

    @objc private func menuOpenSettings() {
        model.activeTab = .settings
    }

    @objc private func menuOpenAbout() {
        model.activeTab = .about
    }

    @objc private func menuCloseWindow() {
        closeWindow()
    }

    @objc private func menuQuitAll() {
        model.quitApp()
    }

    private func openWindow(tab: AppTab) {
        model.activeTab = tab
        let rootView = ContentView(model: model, onClose: { [weak self] in
            self?.closeWindow()
        })
        let hosting = NSHostingController(rootView: rootView)
        hosting.sizingOptions = []

        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 780, height: 580),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        win.title = "draftback"
        win.toolbarStyle = .unified
        win.titleVisibility = .hidden
        win.titlebarAppearsTransparent = false
        win.isReleasedWhenClosed = false
        win.level = .normal
        win.minSize = NSSize(width: 720, height: 540)
        win.contentViewController = hosting
        win.setContentSize(NSSize(width: 780, height: 580))
        win.center()
        win.layoutIfNeeded()
        win.delegate = self
        window = win

        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        model.setWindowVisible(true)
    }

    func closeWindow() {
        model.setWindowVisible(false)
        window?.close()
        NSApp.terminate(nil)
    }

    @objc func windowWillClose(_ notification: Notification) {
        model.setWindowVisible(false)
        NSApp.terminate(nil)
    }
}
