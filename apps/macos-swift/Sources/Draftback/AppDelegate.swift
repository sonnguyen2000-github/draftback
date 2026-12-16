import AppKit
import Carbon
import ServiceManagement
import SwiftUI

@main
enum DraftbackLauncher {
    static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.delegate = delegate
        app.run()
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var model: DraftbackModel!
    private var statusItem: NSStatusItem!
    private var pauseMenuItem: NSMenuItem!
    private var trayMenu: NSMenu!
    private var window: NSWindow?
    private var hotKeyRef: EventHotKeyRef?
    private var eventHandlerRef: EventHandlerRef?

    @objc func applicationDidFinishLaunching(_ notification: Notification) {
        if handleDMGLifecycle() {
            return
        }

        model = DraftbackModel()
        model.onStatusChange = { [weak self] paused in
            self?.syncTrayStatus(paused: paused)
        }
        model.onDockPolicyChange = { [weak self] showDock in
            self?.applyDockPolicy(showDock: showDock)
        }
        model.onOpenAtLoginChange = { [weak self] enabled in
            self?.applyOpenAtLogin(enabled: enabled)
        }
        model.onEngineStarted = { [weak self] in
            guard let self else { return }
            self.applyDockPolicy(showDock: self.model.settings.show_dock_icon)
            self.syncTrayStatus(paused: self.model.status.paused)
            self.model.setInputSource(self.currentCarbonInputSourceID())
        }

        if let iconURL = resolveProjectAsset("128x128@2x.png"),
           let appIcon = NSImage(contentsOf: iconURL) {
            NSApp.applicationIconImage = appIcon
        }
        applyDockPolicy(showDock: model.needsOnboarding ? true : model.settings.show_dock_icon)

        setupMainMenu()
        setupTray()
        setupInputSourceObserver()
        registerGlobalShortcut()
        if model.needsOnboarding || CommandLine.arguments.contains("--open") {
            openWindow(tab: .drafts)
        }
    }

    @objc func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        openWindow(tab: .drafts)
        return true
    }

    @objc func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    @objc func applicationWillTerminate(_ notification: Notification) {
        if let hotKeyRef {
            UnregisterEventHotKey(hotKeyRef)
        }
        if let eventHandlerRef {
            RemoveEventHandler(eventHandlerRef)
        }
    }

    private func applyDockPolicy(showDock: Bool) {
        let target: NSApplication.ActivationPolicy = showDock ? .regular : .accessory
        guard NSApp.activationPolicy() != target else { return }
        let wasVisible = window?.isVisible == true
        NSApp.setActivationPolicy(target)
        if showDock,
           let iconURL = resolveProjectAsset("128x128@2x.png"),
           let appIcon = NSImage(contentsOf: iconURL) {
            NSApp.applicationIconImage = appIcon
        }
        if wasVisible {
            DispatchQueue.main.async { [weak self] in
                self?.window?.makeKeyAndOrderFront(nil)
                NSApp.activate(ignoringOtherApps: true)
            }
        }
    }

    private func applyOpenAtLogin(enabled: Bool) {
        if Bundle.main.bundlePath.hasSuffix(".app") {
            do {
                if enabled {
                    try SMAppService.mainApp.register()
                } else {
                    try SMAppService.mainApp.unregister()
                }
            } catch {
                NSLog("draftback: SMAppService open_at_login failed: \(error)")
            }
            return
        }

        let fm = FileManager.default
        let launchAgentsDir = fm.homeDirectoryForCurrentUser.appendingPathComponent("Library/LaunchAgents")
        let plistURL = launchAgentsDir.appendingPathComponent("com.draftback.app.plist")

        if enabled {
            guard let execPath = Bundle.main.executablePath ?? CommandLine.arguments.first else {
                return
            }
            let plist: [String: Any] = [
                "Label": "com.draftback.app",
                "ProgramArguments": [execPath],
                "RunAtLoad": true,
                "KeepAlive": false,
            ]
            do {
                try fm.createDirectory(at: launchAgentsDir, withIntermediateDirectories: true)
                let data = try PropertyListSerialization.data(
                    fromPropertyList: plist,
                    format: .xml,
                    options: 0
                )
                try data.write(to: plistURL, options: .atomic)
            } catch {
                NSLog("draftback: failed to write LaunchAgent plist: \(error)")
            }
        } else {
            if fm.fileExists(atPath: plistURL.path) {
                try? fm.removeItem(at: plistURL)
            }
        }
    }

    private func setupMainMenu() {
        let mainMenu = NSMenu()

        let appMenuItem = NSMenuItem()
        mainMenu.addItem(appMenuItem)
        let appMenu = NSMenu(title: "draftback")

        let aboutItem = NSMenuItem(
            title: "About draftback",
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

        let closeItem = NSMenuItem(
            title: "Close Window",
            action: #selector(menuCloseWindow),
            keyEquivalent: "w"
        )
        closeItem.target = self
        appMenu.addItem(closeItem)
        appMenu.addItem(.separator())

        let quitItem = NSMenuItem(
            title: "Quit draftback",
            action: #selector(NSApplication.terminate(_:)),
            keyEquivalent: "q"
        )
        appMenu.addItem(quitItem)
        appMenuItem.submenu = appMenu

        let editMenuItem = NSMenuItem()
        mainMenu.addItem(editMenuItem)
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(NSMenuItem(title: "Undo", action: Selector(("undo:")), keyEquivalent: "z"))
        let redoItem = NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        editMenu.addItem(redoItem)
        editMenu.addItem(.separator())
        editMenu.addItem(NSMenuItem(title: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x"))
        editMenu.addItem(NSMenuItem(title: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c"))
        editMenu.addItem(NSMenuItem(title: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v"))
        editMenu.addItem(NSMenuItem(title: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a"))
        editMenuItem.submenu = editMenu

        NSApp.mainMenu = mainMenu
    }

    private func setupTray() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.isVisible = true
        if let button = statusItem.button {
            button.target = self
            button.action = #selector(handleTrayClick(_:))
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
            button.imagePosition = .imageOnly
            button.imageScaling = .scaleProportionallyDown
        }

        let menu = NSMenu()
        let openItem = NSMenuItem(
            title: "Open Quick Search (Cmd+Shift+D)",
            action: #selector(menuOpenSearch),
            keyEquivalent: ""
        )
        openItem.target = self

        pauseMenuItem = NSMenuItem(
            title: trayPauseLabel(paused: false),
            action: #selector(menuTogglePause),
            keyEquivalent: ""
        )
        pauseMenuItem.target = self

        let settingsItem = NSMenuItem(
            title: "Settings",
            action: #selector(menuOpenSettings),
            keyEquivalent: ""
        )
        settingsItem.target = self

        let aboutItem = NSMenuItem(
            title: "About draftback",
            action: #selector(menuOpenAbout),
            keyEquivalent: ""
        )
        aboutItem.target = self

        let quitItem = NSMenuItem(
            title: "Quit draftback",
            action: #selector(menuQuit),
            keyEquivalent: "q"
        )
        quitItem.target = self

        menu.addItem(openItem)
        menu.addItem(pauseMenuItem)
        menu.addItem(settingsItem)
        menu.addItem(aboutItem)
        menu.addItem(quitItem)
        trayMenu = menu

        syncTrayStatus(paused: model.status.paused)
    }

    private func trayPauseLabel(paused: Bool) -> String {
        paused ? "🟡 Paused — Resume Capture" : "🟢 Active — Pause Capture"
    }

    private func syncTrayStatus(paused: Bool) {
        pauseMenuItem?.title = trayPauseLabel(paused: paused)
        if let button = statusItem?.button {
            let iconName = paused ? "tray-paused.png" : "tray-active.png"
            if let url = resolveProjectAsset(iconName), let img = NSImage(contentsOf: url) {
                img.isTemplate = true
                img.size = NSSize(width: 18, height: 18)
                button.image = img
            } else if let fallback = NSImage(
                systemSymbolName: paused ? "pause.circle" : "text.cursor",
                accessibilityDescription: "draftback"
            ) {
                fallback.isTemplate = true
                button.image = fallback
            }
            button.imagePosition = .imageOnly
            button.imageScaling = .scaleProportionallyDown
            button.toolTip = paused ? "draftback — Paused" : "draftback — Active"
        }
    }

    @objc private func handleTrayClick(_ sender: NSStatusBarButton) {
        guard let event = NSApp.currentEvent else {
            toggleWindow()
            return
        }
        if event.type == .rightMouseUp || event.modifierFlags.contains(.control) {
            statusItem.menu = trayMenu
            statusItem.button?.performClick(nil)
            statusItem.menu = nil
        } else {
            toggleWindow()
        }
    }

    @objc private func menuOpenSearch() {
        openWindow(tab: .drafts)
    }

    @objc private func menuTogglePause() {
        model.togglePause()
    }

    @objc private func menuOpenSettings() {
        openWindow(tab: .settings)
    }

    @objc private func menuOpenAbout() {
        openWindow(tab: .about)
    }

    @objc private func menuCloseWindow() {
        closeWindow()
    }

    @objc private func menuQuit() {
        NSApp.terminate(nil)
    }

    private func toggleWindow() {
        if let window, window.isVisible {
            closeWindow()
        } else {
            openWindow(tab: .drafts)
        }
    }

    func openWindow(tab: AppTab) {
        model.activeTab = tab
        if let window {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            model.setWindowVisible(true)
            return
        }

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
        window?.contentViewController = nil
        window?.close()
        window = nil
    }

    @objc func windowWillClose(_ notification: Notification) {
        model.setWindowVisible(false)
        window?.contentViewController = nil
        window = nil
    }

    private func currentCarbonInputSourceID() -> String? {
        let source = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
        guard let rawPtr = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) else {
            return nil
        }
        let cfStr = Unmanaged<CFString>.fromOpaque(rawPtr).takeUnretainedValue()
        return cfStr as String
    }

    private func setupInputSourceObserver() {
        model.setInputSource(currentCarbonInputSourceID())
        DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.model.setInputSource(self.currentCarbonInputSourceID())
            }
        }
    }

    private func registerGlobalShortcut() {
        var eventSpec = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        InstallEventHandler(
            GetApplicationEventTarget(),
            { _, _, userData -> OSStatus in
                guard let userData else { return noErr }
                let delegate = Unmanaged<AppDelegate>.fromOpaque(userData).takeUnretainedValue()
                Task { @MainActor in
                    delegate.toggleWindow()
                }
                return noErr
            },
            1,
            &eventSpec,
            selfPtr,
            &eventHandlerRef
        )

        let hotKeyID = EventHotKeyID(signature: 0x4442_4B31, id: 1) // 'DBK1'
        RegisterEventHotKey(
            UInt32(kVK_ANSI_D),
            UInt32(cmdKey | shiftKey),
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &hotKeyRef
        )
    }

    /// Prompts to move to `/Applications` if launched from a mounted DMG,
    /// or auto-ejects any mounted `Draftback` DMG once launched from `/Applications`.
    private func handleDMGLifecycle() -> Bool {
        let bundlePath = Bundle.main.bundlePath
        guard bundlePath.hasSuffix(".app") else { return false }

        if bundlePath.hasPrefix("/Volumes/") {
            let alert = NSAlert()
            alert.messageText = "Move Draftback to Applications?"
            alert.informativeText = "Draftback works best from your Applications folder. Move it now and eject the installer disk image?"
            alert.alertStyle = .informational
            alert.addButton(withTitle: "Move to Applications")
            alert.addButton(withTitle: "Not Now")
            NSApp.activate(ignoringOtherApps: true)
            if alert.runModal() == .alertFirstButtonReturn {
                let targetPath = "/Applications/Draftback.app"
                let fm = FileManager.default
                do {
                    if fm.fileExists(atPath: targetPath) {
                        try fm.removeItem(atPath: targetPath)
                    }
                    try fm.copyItem(atPath: bundlePath, toPath: targetPath)
                    let proc = Process()
                    proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
                    proc.arguments = ["-n", targetPath]
                    try proc.run()
                    NSApp.terminate(nil)
                    return true
                } catch {
                    NSLog("draftback: failed to move to Applications: \(error)")
                }
            }
            return false
        }

        if bundlePath.hasPrefix("/Applications/")
            || bundlePath.hasPrefix(NSHomeDirectory() + "/Applications/") {
            ejectMountedDraftbackDMGs()
        }
        return false
    }

    private func ejectMountedDraftbackDMGs() {
        DispatchQueue.global(qos: .utility).async {
            let fm = FileManager.default
            let volumesURL = URL(fileURLWithPath: "/Volumes", isDirectory: true)
            guard let items = try? fm.contentsOfDirectory(
                at: volumesURL,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            ) else { return }

            for volURL in items where volURL.lastPathComponent.hasPrefix("Draftback") {
                let appInside = volURL.appendingPathComponent("Draftback.app")
                guard fm.fileExists(atPath: appInside.path) else { continue }
                do {
                    try NSWorkspace.shared.unmountAndEjectDevice(at: volURL)
                } catch {
                    let proc = Process()
                    proc.executableURL = URL(fileURLWithPath: "/usr/sbin/diskutil")
                    proc.arguments = ["eject", volURL.path]
                    proc.standardOutput = FileHandle.nullDevice
                    proc.standardError = FileHandle.nullDevice
                    try? proc.run()
                }
            }
        }
    }
}
