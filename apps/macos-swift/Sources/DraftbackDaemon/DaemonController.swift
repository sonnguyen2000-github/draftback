import AppKit
import CDraftbackFFI
import Darwin
import Foundation

private struct IPCRequest: Decodable {
    let method: String
    let query: String?
    let mode: String?
    let limit: Int?
    let settings_json: String?
    let step: Int?
}

private struct StorageSettingsLite: Decodable {
    let show_dock_icon: Bool
    let open_at_login: Bool
    let auto_update: Bool
}

private struct StorageStatsLite: Decodable {
    let settings: StorageSettingsLite
}

private struct StatusLite: Decodable {
    let paused: Bool
}

@MainActor
final class DaemonController {
    private var engine: OpaquePointer?
    private var lastAppliedOpenAtLogin: Bool?
    private var lastAppliedShowDockIcon: Bool?
    private static let suiteName = "com.draftback.app"
    private static let onboardingKey = "draftback.onboardingCompleted"
    private static let onboardingStepKey = "draftback.onboardingStep"

    var needsOnboarding: Bool
    var onboardingStep: Int = 0
    let updateChecker = UpdateChecker()

    var onStatusChange: ((Bool) -> Void)?
    var onDockPolicyChange: ((Bool) -> Void)?
    var onOpenAtLoginChange: ((Bool) -> Void)?
    var onUpdateChange: ((UpdateInfo) -> Void)?
    var onOpenUI: ((String) -> Void)?
    var onTerminateUI: (() -> Void)?
    var onQuitApp: (() -> Void)?

    private static var sharedDefaults: UserDefaults {
        UserDefaults(suiteName: suiteName) ?? UserDefaults.standard
    }

    private var defaults: UserDefaults {
        Self.sharedDefaults
    }

    init() {
        let prefs = Self.sharedDefaults
        let args = CommandLine.arguments
        if args.contains("--skip-onboarding") {
            needsOnboarding = false
            onboardingStep = 0
        } else if args.contains("--onboarding") {
            needsOnboarding = true
            onboardingStep = 0
            prefs.set(0, forKey: Self.onboardingStepKey)
        } else {
            needsOnboarding = !prefs.bool(forKey: Self.onboardingKey)
            if needsOnboarding {
                onboardingStep = min(max(prefs.integer(forKey: Self.onboardingStepKey), 0), 2)
            }
        }
        if !needsOnboarding || onboardingStep >= 2 {
            startEngine()
        }
        updateChecker.onChange = { [weak self] info in
            self?.onUpdateChange?(info)
        }
        updateChecker.onRequestRelaunch = { [weak self] in
            self?.relaunchApp()
        }
        updateChecker.autoUpdateEnabled = { [weak self] in
            guard let self else { return false }
            return !self.needsOnboarding && self.currentAutoUpdateEnabled
        }
    }

    var currentAutoUpdateEnabled: Bool {
        guard let statsStr = copyStatsJSON(),
              let data = statsStr.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(StorageStatsLite.self, from: data) else {
            return false
        }
        return parsed.settings.auto_update
    }

    func startUpdateChecks() {
        updateChecker.start()
    }

    func installUpdate() {
        updateChecker.installUpdate()
    }

    @discardableResult
    func openUpdate() -> Bool {
        guard let urlStr = updateChecker.info.releaseURL, let url = URL(string: urlStr) else {
            return false
        }
        return NSWorkspace.shared.open(url)
    }

    isolated deinit {
        if let engine {
            draftback_engine_free(engine)
        }
    }

    var currentShowDockIcon: Bool {
        guard let statsStr = copyStatsJSON(),
              let data = statsStr.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(StorageStatsLite.self, from: data) else {
            return false
        }
        return parsed.settings.show_dock_icon
    }

    var currentPaused: Bool {
        guard let statusStr = copyStatusJSON(),
              let data = statusStr.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(StatusLite.self, from: data) else {
            return false
        }
        return parsed.paused
    }

    func startEngine() {
        guard engine == nil else { return }
        engine = draftback_engine_new()
        if let statsStr = copyStatsJSON(),
           let data = statsStr.data(using: .utf8),
           let parsed = try? JSONDecoder().decode(StorageStatsLite.self, from: data) {
            lastAppliedOpenAtLogin = parsed.settings.open_at_login
            if lastAppliedShowDockIcon != parsed.settings.show_dock_icon {
                lastAppliedShowDockIcon = parsed.settings.show_dock_icon
                onDockPolicyChange?(parsed.settings.show_dock_icon)
            }
        }
        onStatusChange?(currentPaused)
    }

    func setInputSource(_ inputSourceID: String?) {
        guard let engine else { return }
        if let inputSourceID {
            inputSourceID.withCString { ptr in
                draftback_set_input_source(engine, ptr)
            }
        } else {
            draftback_set_input_source(engine, nil)
        }
    }

    func togglePause() {
        guard let engine else { return }
        let paused = draftback_toggle_pause(engine)
        onStatusChange?(paused)
    }

    func trimMemory() {
        if let engine {
            draftback_trim_memory(engine)
        }
        malloc_zone_pressure_relief(nil, 0)
    }

    func handleIPC(_ data: Data) -> Data {
        guard let req = try? JSONDecoder().decode(IPCRequest.self, from: data) else {
            return encodeResponse(["ok": false, "error": "invalid_request"])
        }

        switch req.method {
        case "start_engine":
            startEngine()
            return encodeResponse(["ok": true])

        case "get_state":
            let statusJSON = copyStatusJSON() ?? "{}"
            let statsJSON = copyStatsJSON() ?? "{}"
            let rev = engine.map { draftback_poll_revision($0) } ?? 0
            return encodeResponse([
                "ok": true,
                "engine_started": engine != nil,
                "needs_onboarding": needsOnboarding,
                "onboarding_step": onboardingStep,
                "status_json": statusJSON,
                "stats_json": statsJSON,
                "revision": rev,
            ].merging(updateStateFields()) { _, new in new })

        case "poll_revision":
            let rev = engine.map { draftback_poll_revision($0) } ?? 0
            return encodeResponse(["ok": true, "revision": rev].merging(updateStateFields()) { _, new in new })

        case "check_for_update":
            updateChecker.checkNow()
            return encodeResponse(["ok": true].merging(updateStateFields()) { _, new in new })

        case "install_update":
            installUpdate()
            return encodeResponse(["ok": true].merging(updateStateFields()) { _, new in new })

        case "open_update":
            let opened = openUpdate()
            return encodeResponse(["ok": opened])

        case "search_drafts":
            guard let engine else {
                return encodeResponse(["ok": true, "drafts_json": "[]"])
            }
            let query = req.query ?? ""
            let mode = req.mode ?? "auto"
            let limit = req.limit ?? 60
            let raw = query.withCString { qPtr in
                mode.withCString { mPtr in
                    draftback_search_drafts_json(engine, qPtr, mPtr, limit)
                }
            }
            let json = raw.map { ptr -> String in
                defer { draftback_free_string(ptr) }
                return String(cString: ptr)
            } ?? "[]"
            return encodeResponse(["ok": true, "drafts_json": json])

        case "update_settings":
            guard let engine, let jsonStr = req.settings_json else {
                return encodeResponse(["ok": false, "error": "missing_settings"])
            }
            let raw = jsonStr.withCString { ptr in
                draftback_update_settings_json(engine, ptr)
            }
            let outJSON = raw.map { ptr -> String in
                defer { draftback_free_string(ptr) }
                return String(cString: ptr)
            } ?? "{}"
            if let data = outJSON.data(using: .utf8),
               let parsed = try? JSONDecoder().decode(StorageStatsLite.self, from: data) {
                if lastAppliedShowDockIcon != parsed.settings.show_dock_icon {
                    lastAppliedShowDockIcon = parsed.settings.show_dock_icon
                    onDockPolicyChange?(parsed.settings.show_dock_icon)
                }
                if lastAppliedOpenAtLogin != parsed.settings.open_at_login {
                    lastAppliedOpenAtLogin = parsed.settings.open_at_login
                    onOpenAtLoginChange?(parsed.settings.open_at_login)
                }
                if parsed.settings.auto_update {
                    updateChecker.considerAutoInstall()
                }
            }
            return encodeResponse(["ok": true, "stats_json": outJSON])

        case "toggle_pause":
            togglePause()
            return encodeResponse(["ok": true, "paused": currentPaused])

        case "prune_now":
            guard let engine, let raw = draftback_prune_now_json(engine) else {
                return encodeResponse(["ok": true, "prune_json": "{}"])
            }
            defer { draftback_free_string(raw) }
            return encodeResponse(["ok": true, "prune_json": String(cString: raw)])

        case "clear_all":
            let count = engine.map { draftback_clear_all($0) } ?? 0
            return encodeResponse(["ok": true, "deleted": count])

        case "request_accessibility":
            let granted = draftback_request_accessibility()
            if !granted {
                openPrivacyPane("Privacy_Accessibility")
            }
            return encodeResponse(["ok": true, "granted": granted])

        case "request_input_monitoring":
            let granted = CGRequestListenEventAccess()
            if !granted {
                openPrivacyPane("Privacy_ListenEvent")
            }
            return encodeResponse(["ok": true, "granted": granted])

        case "reset_accessibility":
            runTool("/usr/bin/tccutil", ["reset", "Accessibility", Self.suiteName])
            let granted = draftback_request_accessibility()
            if !granted {
                openPrivacyPane("Privacy_Accessibility")
            }
            return encodeResponse(["ok": true, "granted": granted])

        case "reset_input_monitoring":
            runTool("/usr/bin/tccutil", ["reset", "ListenEvent", Self.suiteName])
            let granted = CGRequestListenEventAccess()
            if !granted {
                openPrivacyPane("Privacy_ListenEvent")
            }
            return encodeResponse(["ok": true, "granted": granted])

        case "set_onboarding_step":
            let clamped = min(max(req.step ?? 0, 0), 2)
            onboardingStep = clamped
            defaults.set(clamped, forKey: Self.onboardingStepKey)
            return encodeResponse(["ok": true, "onboarding_step": clamped])

        case "complete_onboarding":
            startEngine()
            defaults.set(true, forKey: Self.onboardingKey)
            defaults.removeObject(forKey: Self.onboardingStepKey)
            onboardingStep = 0
            needsOnboarding = false
            updateChecker.considerAutoInstall()
            return encodeResponse(["ok": true])

        case "trim_memory":
            trimMemory()
            return encodeResponse(["ok": true])

        case "relaunch_app":
            relaunchApp()
            return encodeResponse(["ok": true])

        case "uninstall":
            uninstallCompletely()
            return encodeResponse(["ok": true])

        case "quit_app":
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
                self?.onQuitApp?()
            }
            return encodeResponse(["ok": true])

        default:
            return encodeResponse(["ok": false, "error": "unknown_method"])
        }
    }

    private func copyStatusJSON() -> String? {
        guard let engine, let raw = draftback_get_status_json(engine) else { return nil }
        defer { draftback_free_string(raw) }
        return String(cString: raw)
    }

    private func copyStatsJSON() -> String? {
        guard let engine, let raw = draftback_get_storage_stats_json(engine) else { return nil }
        defer { draftback_free_string(raw) }
        return String(cString: raw)
    }

    private func openPrivacyPane(_ anchor: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(anchor)") {
            NSWorkspace.shared.open(url)
        }
    }

    private func runTool(_ path: String, _ args: [String]) {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: path)
        proc.arguments = args
        proc.standardOutput = Pipe()
        proc.standardError = Pipe()
        try? proc.run()
        proc.waitUntilExit()
    }

    private func relaunchApp() {
        onTerminateUI?()
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/bin/sh")
        if Bundle.main.bundlePath.hasSuffix(".app") {
            proc.arguments = ["-c", "sleep 0.3 && /usr/bin/open -n \"$1\" --args --open", "_", Bundle.main.bundlePath]
        } else if let execPath = Bundle.main.executablePath ?? CommandLine.arguments.first {
            proc.arguments = ["-c", "sleep 0.3 && \"$1\" --open", "_", execPath]
        } else {
            return
        }
        try? proc.run()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            NSApp.terminate(nil)
        }
    }

    private func uninstallCompletely() {
        onTerminateUI?()
        onOpenAtLoginChange?(false)

        if let eng = engine {
            draftback_engine_free(eng)
            engine = nil
        }

        let bundleId = Bundle.main.bundleIdentifier ?? Self.suiteName
        defaults.removeObject(forKey: Self.onboardingKey)
        defaults.removeObject(forKey: Self.onboardingStepKey)
        defaults.removePersistentDomain(forName: bundleId)

        let appPath = Bundle.main.bundlePath.hasSuffix(".app") ? Bundle.main.bundlePath : ""
        let script = """
        sleep 0.5
        rm -rf "$HOME/Library/Application Support/com.draftback.draftback" "$HOME/Library/Application Support/draftback" "$HOME/Library/Application Support/com.draftback.app"
        rm -f "$HOME/Library/LaunchAgents/com.draftback.app.plist"
        /usr/bin/defaults delete "$1" 2>/dev/null || true
        rm -f "$HOME/Library/Preferences/$1.plist"
        /usr/bin/security delete-generic-password -s "com.draftback.daemon" -a "db-encryption-key" 2>/dev/null || true
        /usr/bin/tccutil reset Accessibility "$1" 2>/dev/null || true
        /usr/bin/tccutil reset ListenEvent "$1" 2>/dev/null || true
        for BREW in /opt/homebrew/bin/brew /usr/local/bin/brew; do
          if [ -x "$BREW" ] && "$BREW" list --cask draftback >/dev/null 2>&1; then
            "$BREW" uninstall --cask --force draftback >/dev/null 2>&1 || true
          fi
        done
        rm -rf /opt/homebrew/Caskroom/draftback /usr/local/Caskroom/draftback
        if [ -n "$2" ] && [ -d "$2" ]; then
          rm -rf "$2"
        fi
        """
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/bin/sh")
        proc.arguments = ["-c", script, "_", bundleId, appPath]
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        try? proc.run()

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            NSApp.terminate(nil)
        }
    }

    private func updateStateFields() -> [String: Any] {
        let info = updateChecker.info
        return [
            "current_version": info.currentVersion,
            "update_available": info.updateAvailable,
            "latest_version": info.latestVersion ?? "",
            "release_url": info.releaseURL ?? "",
            "update_checking": info.isChecking,
            "update_error": info.lastError ?? "",
            "update_installing": info.isInstalling,
            "update_stage": info.installStage ?? "",
            "update_progress": info.installProgress,
            "update_install_error": info.installError ?? "",
        ]
    }

    private func encodeResponse(_ dict: [String: Any]) -> Data {
        (try? JSONSerialization.data(withJSONObject: dict)) ?? Data("{\"ok\":false}".utf8)
    }
}
