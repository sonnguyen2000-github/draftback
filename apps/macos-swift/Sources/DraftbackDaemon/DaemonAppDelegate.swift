import AppKit
import Carbon
import Foundation
import ServiceManagement

@main
enum DraftbackDaemonLauncher {
    static func main() {
        let app = NSApplication.shared
        let delegate = DaemonAppDelegate()
        app.delegate = delegate
        app.run()
    }
}

final class DaemonAppDelegate: NSObject, NSApplicationDelegate {
    private var controller: DaemonController!
    private var ipcServer: IPCServer?
    private var statusItem: NSStatusItem!
    private var pauseMenuItem: NSMenuItem!
    private var updateMenuItem: NSMenuItem!
    private var trayMenu: NSMenu!
    private var uiProcess: Process?
    private var uiTab: String = "drafts"
    private var hotKeyRef: EventHotKeyRef?
    private var eventHandlerRef: EventHandlerRef?

    private var socketPath: String {
        let appSupport = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/com.draftback.draftback")
        return appSupport.appendingPathComponent("ipc.sock").path
    }

    @objc func applicationDidFinishLaunching(_ notification: Notification) {
        if handleDMGLifecycle() {
            return
        }

        controller = DaemonController()
        controller.onStatusChange = { [weak self] paused in
            self?.syncTrayStatus(paused: paused)
        }
        controller.onDockPolicyChange = { [weak self] _ in
            self?.syncDaemonDockPolicy()
        }
        controller.onOpenAtLoginChange = { [weak self] enabled in
            self?.applyOpenAtLogin(enabled: enabled)
        }
        controller.onUpdateChange = { [weak self] info in
            self?.syncUpdateState(info)
        }
        controller.onOpenUI = { [weak self] tab in
            self?.openUI(tab: tab)
        }
        controller.onTerminateUI = { [weak self] in
            self?.closeUI()
        }
        controller.onQuitApp = { [weak self] in
            self?.closeUI()
            NSApp.terminate(nil)
        }

        let server = IPCServer(socketPath: socketPath) { [weak self] reqData in
            guard let self else { return Data("{\"ok\":false}".utf8) }
            return self.controller.handleIPC(reqData)
        }
        do {
            try server.start()
            ipcServer = server
        } catch {
            NSLog("draftback: failed to start IPC server: \(error)")
        }

        setupMainMenu()
        syncDaemonDockPolicy()
        setupTray()
        syncTrayStatus(paused: controller.currentPaused)
        syncUpdateState(controller.updateChecker.info)
        controller.startUpdateChecks()
        setupInputSourceObserver()
        registerGlobalShortcut()

        if controller.needsOnboarding || CommandLine.arguments.contains("--open") {
            openUI(tab: "drafts")
        }
    }

    @objc func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        openUI(tab: nil)
        return true
    }

    @objc func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    @objc func applicationWillTerminate(_ notification: Notification) {
        closeUI()
        ipcServer?.stop()
        if let hotKeyRef {
            UnregisterEventHotKey(hotKeyRef)
        }
        if let eventHandlerRef {
            RemoveEventHandler(eventHandlerRef)
        }
    }

    private func syncDaemonDockPolicy() {
        // The daemon is the single owner of the Dock tile and app menu bar
        // whenever an icon/menu should be visible:
        //   - Show Dock icon ON  -> regular always (stable tile across window open/close)
        //   - Show Dock icon OFF -> regular only while the UI window is open
        //     (provides menu bar), accessory when closed (no Dock icon).
        // Toggling Show Dock icon while the window is open never swaps Dock
        // tile ownership between processes, avoiding icon disappear/reappear.
        let uiRunning = uiProcess?.isRunning == true
        let showDock = controller.currentShowDockIcon || uiRunning
        let target: NSApplication.ActivationPolicy = showDock ? .regular : .accessory
        if showDock,
           let iconURL = resolveAsset("128x128@2x.png"),
           let appIcon = NSImage(contentsOf: iconURL) {
            NSApp.applicationIconImage = appIcon
        }
        if NSApp.activationPolicy() != target {
            NSApp.setActivationPolicy(target)
        }
        if showDock, uiRunning {
            NSApp.activate(ignoringOtherApps: true)
        }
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
        let quitItem = NSMenuItem(
            title: "Quit Draftback",
            action: #selector(menuQuit),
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
        let editItems: [(String, String, String)] = [
            ("Undo", "undo:", "z"),
            ("Redo", "redo:", "Z"),
            ("", "", ""),
            ("Cut", "cut:", "x"),
            ("Copy", "copy:", "c"),
            ("Paste", "paste:", "v"),
            ("Select All", "selectAll:", "a"),
        ]
        for (title, selectorName, key) in editItems {
            if title.isEmpty {
                editMenu.addItem(.separator())
                continue
            }
            let item = NSMenuItem(
                title: title,
                action: #selector(menuForwardEdit(_:)),
                keyEquivalent: key
            )
            item.target = self
            item.representedObject = selectorName
            editMenu.addItem(item)
        }
        editMenuItem.submenu = editMenu

        let windowMenuItem = NSMenuItem()
        mainMenu.addItem(windowMenuItem)
        let windowMenu = NSMenu(title: "Window")
        let windowItems: [(String, String, String)] = [
            ("Minimize", "minimize", "m"),
            ("Zoom", "zoom", ""),
            ("", "", ""),
            ("Bring All to Front", "bringToFront", ""),
        ]
        for (title, command, key) in windowItems {
            if title.isEmpty {
                windowMenu.addItem(.separator())
                continue
            }
            let item = NSMenuItem(
                title: title,
                action: #selector(menuForwardWindow(_:)),
                keyEquivalent: key
            )
            item.target = self
            item.representedObject = command
            windowMenu.addItem(item)
        }
        windowMenuItem.submenu = windowMenu

        NSApp.mainMenu = mainMenu
    }

    private func postUICommand(_ command: String, selector: String? = nil) {
        guard uiProcess?.isRunning == true else { return }
        var info: [String: Any] = ["command": command]
        if let selector {
            info["selector"] = selector
        }
        DistributedNotificationCenter.default().postNotificationName(
            NSNotification.Name("com.draftback.ui.command"),
            object: nil,
            userInfo: info,
            deliverImmediately: true
        )
    }

    @objc private func menuCloseWindow() {
        postUICommand("close")
    }

    @objc private func menuForwardEdit(_ sender: NSMenuItem) {
        guard let selectorName = sender.representedObject as? String else { return }
        postUICommand("selector", selector: selectorName)
    }

    @objc private func menuForwardWindow(_ sender: NSMenuItem) {
        guard let command = sender.representedObject as? String else { return }
        postUICommand(command)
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
        let updateItem = NSMenuItem(
            title: "Update Available",
            action: #selector(menuOpenUpdate),
            keyEquivalent: ""
        )
        updateItem.target = self
        updateItem.isHidden = true
        updateMenuItem = updateItem

        let openItem = NSMenuItem(
            title: "Open Draftback (Cmd+Shift+D)",
            action: #selector(menuOpenApp),
            keyEquivalent: ""
        )
        openItem.target = self

        pauseMenuItem = NSMenuItem(
            title: trayPauseLabel(paused: false),
            action: #selector(menuTogglePause),
            keyEquivalent: ""
        )
        pauseMenuItem.attributedTitle = trayPauseAttributedTitle(paused: false)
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

        menu.addItem(updateItem)
        menu.addItem(openItem)
        menu.addItem(pauseMenuItem)
        menu.addItem(.separator())
        menu.addItem(settingsItem)
        menu.addItem(aboutItem)
        menu.addItem(.separator())
        menu.addItem(quitItem)
        trayMenu = menu
    }

    private func trayPauseLabel(paused: Bool) -> String {
        paused ? "● Paused — Resume Capture" : "● Active — Pause Capture"
    }

    private func trayPauseAttributedTitle(paused: Bool) -> NSAttributedString {
        let font = NSFont.menuFont(ofSize: 0)
        let dotColor: NSColor = paused ? .systemYellow : .systemGreen
        let text = paused ? " Paused — Resume Capture" : " Active — Pause Capture"
        let result = NSMutableAttributedString(
            string: "●",
            attributes: [.foregroundColor: dotColor, .font: font]
        )
        result.append(NSAttributedString(string: text, attributes: [.font: font]))
        return result
    }

    private func syncUpdateState(_ info: UpdateInfo) {
        guard let item = updateMenuItem else { return }
        if info.updateAvailable, let latest = info.latestVersion {
            let font = NSFont.menuFont(ofSize: 0)
            if info.isInstalling {
                let percent = Int((min(max(info.installProgress, 0), 1)) * 100)
                item.attributedTitle = NSAttributedString(
                    string: "\(info.installStage ?? "Updating…") \(percent)%",
                    attributes: [.font: font, .foregroundColor: NSColor.secondaryLabelColor]
                )
                item.isEnabled = false
            } else {
                let bold = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask)
                item.attributedTitle = NSAttributedString(
                    string: "⤓ Update Available — v\(latest)",
                    attributes: [.font: bold, .foregroundColor: NSColor.controlAccentColor]
                )
                item.isEnabled = true
            }
            item.isHidden = false
        } else {
            item.isHidden = true
        }
    }

    private func syncTrayStatus(paused: Bool) {
        pauseMenuItem?.title = trayPauseLabel(paused: paused)
        pauseMenuItem?.attributedTitle = trayPauseAttributedTitle(paused: paused)
        if let button = statusItem?.button {
            let iconName = paused ? "tray-paused.png" : "tray-active.png"
            if let url = resolveAsset(iconName), let img = NSImage(contentsOf: url) {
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
        // Left and right click both open the menu; opening/focusing the app
        // window is handled explicitly by the "Open Draftback" menu item.
        statusItem.menu = trayMenu
        statusItem.button?.performClick(nil)
        statusItem.menu = nil
    }

    @objc private func menuOpenSearch() {
        openUI(tab: "drafts")
    }

    @objc private func menuOpenApp() {
        openUI(tab: nil)
    }

    @objc private func menuTogglePause() {
        controller.togglePause()
    }

    @objc private func menuOpenSettings() {
        openUI(tab: "settings")
    }

    @objc private func menuOpenAbout() {
        openUI(tab: "about")
    }

    @objc private func menuOpenUpdate() {
        controller.installUpdate()
    }

    @objc private func menuQuit() {
        closeUI()
        NSApp.terminate(nil)
    }

    private func toggleUI() {
        if let proc = uiProcess, proc.isRunning {
            let isFront = NSRunningApplication(processIdentifier: proc.processIdentifier)?.isActive == true
            if isFront {
                closeUI()
            } else {
                activateRunningUI(proc, tab: nil)
            }
        } else {
            openUI(tab: "drafts")
        }
    }

    private func resolveUIBinaryURL() -> URL? {
        let fm = FileManager.default
        if Bundle.main.bundlePath.hasSuffix(".app") {
            let bundled = Bundle.main.bundleURL
                .appendingPathComponent("Contents/Helpers/DraftbackUI.app/Contents/MacOS/DraftbackUI")
            if fm.isExecutableFile(atPath: bundled.path) {
                return bundled
            }
            let legacy = Bundle.main.bundleURL
                .appendingPathComponent("Contents/Helpers/DraftbackUI")
            if fm.isExecutableFile(atPath: legacy.path) {
                return legacy
            }
        }
        if let execURL = Bundle.main.executableURL {
            let sibling = execURL.deletingLastPathComponent().appendingPathComponent("DraftbackUI")
            if fm.isExecutableFile(atPath: sibling.path) {
                return sibling
            }
        }
        return nil
    }

    private func activateRunningUI(_ proc: Process, tab: String?) {
        if let tab {
            uiTab = tab
        }
        // Daemon stays the regular app owning the menu bar while the UI is
        // running; keep it active and let the helper focus its window.
        NSApp.activate(ignoringOtherApps: true)
        let info: [String: Any]? = tab.map { ["tab": $0] }
        DistributedNotificationCenter.default().postNotificationName(
            NSNotification.Name("com.draftback.ui.activate"),
            object: nil,
            userInfo: info,
            deliverImmediately: true
        )
    }

    private func openUI(tab: String?) {
        if let proc = uiProcess, proc.isRunning {
            activateRunningUI(proc, tab: tab)
            return
        }

        guard let helperURL = resolveUIBinaryURL() else {
            NSLog("draftback: DraftbackUI helper binary not found")
            return
        }

        let targetTab = tab ?? "drafts"
        uiTab = targetTab
        let proc = Process()
        proc.executableURL = helperURL
        proc.arguments = ["--socket", socketPath, "--tab", targetTab]
        proc.terminationHandler = { [weak self] terminated in
            Task { @MainActor [weak self] in
                guard let self else { return }
                if self.uiProcess === terminated {
                    self.uiProcess = nil
                }
                self.syncDaemonDockPolicy()
                self.controller.trimMemory()
            }
        }
        do {
            try proc.run()
            uiProcess = proc
            syncDaemonDockPolicy()
        } catch {
            NSLog("draftback: failed to launch DraftbackUI: \(error)")
        }
    }

    private func closeUI() {
        if let proc = uiProcess, proc.isRunning {
            proc.terminate()
        }
        uiProcess = nil
        controller?.trimMemory()
        // Restore daemon Dock policy once the helper exits (terminationHandler);
        // also schedule a fallback in case the process already exited.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
            guard let self, self.uiProcess == nil else { return }
            self.syncDaemonDockPolicy()
        }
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
        controller.setInputSource(currentCarbonInputSourceID())
        DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.controller.setInputSource(self.currentCarbonInputSourceID())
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
                let delegate = Unmanaged<DaemonAppDelegate>.fromOpaque(userData).takeUnretainedValue()
                Task { @MainActor in
                    delegate.toggleUI()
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

    private func resolveAsset(_ name: String) -> URL? {
        let fm = FileManager.default
        let candidates = [
            Bundle.main.resourceURL?.appendingPathComponent(name),
            URL(fileURLWithPath: fm.currentDirectoryPath).appendingPathComponent("../../crates/app/icons/\(name)"),
            URL(fileURLWithPath: fm.currentDirectoryPath).appendingPathComponent("crates/app/icons/\(name)"),
            URL(fileURLWithPath: "/Volumes/T7/draftback/crates/app/icons/\(name)"),
        ]
        for url in candidates.compactMap({ $0 }) {
            if fm.fileExists(atPath: url.path) {
                return url
            }
        }
        return nil
    }
}
