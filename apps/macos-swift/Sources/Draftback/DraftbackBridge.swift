import AppKit
import CDraftbackFFI
import CoreGraphics
import Darwin
import Foundation
import Observation

enum DecodeMode: String, CaseIterable, Identifiable {
    case auto
    case raw

    var id: String { rawValue }

    var label: String {
        switch self {
        case .auto: "Auto"
        case .raw: "Raw"
        }
    }
}

enum FallbackDecoderPreference: String, Codable, CaseIterable, Identifiable {
    case auto
    case raw
    case telex
    case vni
    case korean
    case japanese

    var id: String { rawValue }

    var label: String {
        switch self {
        case .auto: "Auto (macOS Keyboard)"
        case .raw: "None (Raw / English)"
        case .telex: "Vietnamese (Telex)"
        case .vni: "Vietnamese (VNI)"
        case .korean: "Korean (2-Set)"
        case .japanese: "Japanese (Romaji)"
        }
    }
}

enum ThemePreference: String, Codable, CaseIterable, Identifiable {
    case system
    case dark
    case light

    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: "System"
        case .dark: "Dark"
        case .light: "Light"
        }
    }
}

enum AppTab: String, CaseIterable, Identifiable {
    case drafts
    case settings
    case about

    var id: String { rawValue }

    var label: String {
        switch self {
        case .drafts: "Drafts"
        case .settings: "Settings"
        case .about: "About"
        }
    }

    var symbol: String {
        switch self {
        case .drafts: "clock.arrow.circlepath"
        case .settings: "gearshape"
        case .about: "info.circle"
        }
    }
}

struct AppStatus: Codable, Equatable {
    let accessibility: Bool
    let input_monitoring: Bool
    let store_ready: Bool
    let store_error: String?
    let paused: Bool
    let shortcut: String
}

struct DraftItem: Codable, Identifiable, Equatable {
    let id: Int64
    let app_name: String
    let bundle_id: String?
    let window_title: String?
    let source: String
    let text: String
    let raw_text: String
    let input_source_id: String?
    let updated_at_ms: UInt64
}

struct StorageSettings: Codable, Equatable {
    var ttl_hours: Int
    var max_disk_mb: Int
    var max_ram_cache_mb: Int
    var ignore_option_shortcuts: Bool
    var show_advanced: Bool
    var show_dock_icon: Bool
    var open_at_login: Bool = false
    var theme: ThemePreference
    var fallback_decoder: FallbackDecoderPreference = .auto
}

struct StorageStats: Codable, Equatable {
    let draft_count: Int
    let total_text_bytes: Int
    let db_file_bytes: UInt64
    let settings: StorageSettings
}

struct PruneStats: Codable, Equatable {
    let expired_deleted: Int
    let cap_deleted: Int
}

@Observable
final class DraftbackModel {
    private var engine: OpaquePointer?
    private var lastRevision: UInt64 = 0
    private var pollTimer: Timer?
    private var iconCache: [String: NSImage] = [:]

    var status = AppStatus(
        accessibility: false,
        input_monitoring: false,
        store_ready: false,
        store_error: nil,
        paused: false,
        shortcut: "Cmd+Shift+D"
    )
    var drafts: [DraftItem] = []
    var selectedDraftID: Int64?
    var searchQuery: String = ""
    var decodeMode: DecodeMode = .auto
    var activeTab: AppTab = .drafts

    var settings = StorageSettings(
        ttl_hours: 48,
        max_disk_mb: 50,
        max_ram_cache_mb: 16,
        ignore_option_shortcuts: true,
        show_advanced: false,
        show_dock_icon: false,
        theme: .system
    )
    var storageStats = StorageStats(
        draft_count: 0,
        total_text_bytes: 0,
        db_file_bytes: 0,
        settings: StorageSettings(
            ttl_hours: 48,
            max_disk_mb: 50,
            max_ram_cache_mb: 16,
            ignore_option_shortcuts: true,
            show_advanced: false,
            show_dock_icon: false,
            theme: .system
        )
    )
    var settingsHint: String = ""
    var toastMessage: String?

    var onStatusChange: ((Bool) -> Void)?
    var onDockPolicyChange: ((Bool) -> Void)?
    var onOpenAtLoginChange: ((Bool) -> Void)?
    var onThemeChange: ((ThemePreference) -> Void)?
    var onEngineStarted: (() -> Void)?
    private var permissionPollTick: Int = 0
    private var lastAppliedOpenAtLogin: Bool?
    private var lastAppliedTheme: ThemePreference?
    private static let onboardingKey = "draftback.onboardingCompleted"
    private static let onboardingStepKey = "draftback.onboardingStep"

    var needsOnboarding: Bool
    var onboardingStep: Int = 0
    var engineStarted: Bool { engine != nil }

    init() {
        let args = CommandLine.arguments
        if args.contains("--skip-onboarding") {
            needsOnboarding = false
            onboardingStep = 0
        } else if args.contains("--onboarding") {
            needsOnboarding = true
            onboardingStep = 0
            UserDefaults.standard.set(0, forKey: Self.onboardingStepKey)
        } else {
            needsOnboarding = !UserDefaults.standard.bool(forKey: Self.onboardingKey)
            if needsOnboarding {
                onboardingStep = min(max(UserDefaults.standard.integer(forKey: Self.onboardingStepKey), 0), 2)
            }
        }
        if !needsOnboarding || onboardingStep >= 2 {
            startEngine()
        }
    }

    func setOnboardingStep(_ step: Int) {
        let clamped = min(max(step, 0), 2)
        onboardingStep = clamped
        UserDefaults.standard.set(clamped, forKey: Self.onboardingStepKey)
    }

    func startEngine() {
        guard engine == nil else { return }
        engine = draftback_engine_new()
        refreshStatus()
        refreshStorageStats()
        refreshDrafts()
        applyTheme()
        onEngineStarted?()
    }

    func completeOnboarding() {
        startEngine()
        UserDefaults.standard.set(true, forKey: Self.onboardingKey)
        UserDefaults.standard.removeObject(forKey: Self.onboardingStepKey)
        onboardingStep = 0
        needsOnboarding = false
        setWindowVisible(true)
    }

    isolated deinit {
        pollTimer?.invalidate()
        if let engine {
            draftback_engine_free(engine)
        }
    }

    func setWindowVisible(_ visible: Bool) {
        pollTimer?.invalidate()
        pollTimer = nil
        guard visible else {
            iconCache.removeAll()
            drafts.removeAll()
            if let engine {
                draftback_trim_memory(engine)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                malloc_zone_pressure_relief(nil, 0)
            }
            return
        }

        refreshAll()
        pollTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.checkRevision()
            }
        }
    }

    private func checkRevision() {
        guard let engine else { return }
        let rev = draftback_poll_revision(engine)
        if rev != lastRevision {
            lastRevision = rev
            refreshStatus()
            refreshDrafts()
            if activeTab == .settings {
                refreshStorageStats()
            }
        } else if !status.accessibility || !status.input_monitoring {
            permissionPollTick += 1
            if permissionPollTick % 3 == 0 {
                refreshStatus()
            }
        }
    }

    func refreshAll() {
        refreshStatus()
        refreshStorageStats()
        refreshDrafts()
        if let engine {
            lastRevision = draftback_poll_revision(engine)
        }
    }

    func refreshStatus() {
        guard let engine, let raw = draftback_get_status_json(engine) else { return }
        defer { draftback_free_string(raw) }
        if let data = String(cString: raw).data(using: .utf8),
           let decoded = try? JSONDecoder().decode(AppStatus.self, from: data) {
            let pauseChanged = decoded.paused != status.paused
            status = decoded
            if pauseChanged {
                onStatusChange?(decoded.paused)
            }
        }
    }

    func refreshDrafts() {
        guard let engine else { return }
        let raw = searchQuery.withCString { qPtr in
            decodeMode.rawValue.withCString { mPtr in
                draftback_search_drafts_json(engine, qPtr, mPtr, 60)
            }
        }
        guard let raw else { return }
        defer { draftback_free_string(raw) }
        if let data = String(cString: raw).data(using: .utf8),
           let decoded = try? JSONDecoder().decode([DraftItem].self, from: data) {
            drafts = decoded
            if let sel = selectedDraftID, decoded.contains(where: { $0.id == sel }) {
                return
            }
            selectedDraftID = decoded.first?.id
        }
    }

    func refreshStorageStats() {
        guard let engine, let raw = draftback_get_storage_stats_json(engine) else { return }
        defer { draftback_free_string(raw) }
        if let data = String(cString: raw).data(using: .utf8),
           let decoded = try? JSONDecoder().decode(StorageStats.self, from: data) {
            storageStats = decoded
            settings = decoded.settings
            if lastAppliedOpenAtLogin == nil {
                lastAppliedOpenAtLogin = decoded.settings.open_at_login
            }
        }
    }

    func saveSettings(hint: String = "Saved") {
        guard let engine,
              let encoded = try? JSONEncoder().encode(settings),
              let json = String(data: encoded, encoding: .utf8) else { return }

        let prevFallback = settings.fallback_decoder
        let prevAdvanced = settings.show_advanced

        let raw = json.withCString { ptr in
            draftback_update_settings_json(engine, ptr)
        }
        if let raw {
            defer { draftback_free_string(raw) }
            if let data = String(cString: raw).data(using: .utf8),
               let decoded = try? JSONDecoder().decode(StorageStats.self, from: data) {
                storageStats = decoded
                if decoded.settings != settings {
                    settings = decoded.settings
                }
            }
        }
        onDockPolicyChange?(settings.show_dock_icon)
        if lastAppliedOpenAtLogin != settings.open_at_login {
            lastAppliedOpenAtLogin = settings.open_at_login
            onOpenAtLoginChange?(settings.open_at_login)
        }
        applyTheme()
        if prevFallback != settings.fallback_decoder || prevAdvanced != settings.show_advanced {
            refreshDrafts()
        }
        showSettingsHint(hint)
    }

    func applyTheme() {
        guard lastAppliedTheme != settings.theme else { return }
        lastAppliedTheme = settings.theme
        switch settings.theme {
        case .system:
            NSApp.appearance = nil
        case .dark:
            NSApp.appearance = NSAppearance(named: .darkAqua)
        case .light:
            NSApp.appearance = NSAppearance(named: .aqua)
        }
        onThemeChange?(settings.theme)
    }

    func togglePause() {
        guard let engine else { return }
        let paused = draftback_toggle_pause(engine)
        refreshStatus()
        onStatusChange?(paused)
    }

    func pruneNow() {
        guard let engine, let raw = draftback_prune_now_json(engine) else { return }
        defer { draftback_free_string(raw) }
        let stats = String(cString: raw).data(using: .utf8)
            .flatMap { try? JSONDecoder().decode(PruneStats.self, from: $0) }
        refreshStorageStats()
        refreshDrafts()
        if let stats {
            let total = stats.expired_deleted + stats.cap_deleted
            showSettingsHint(
                total > 0
                    ? "Pruned \(stats.expired_deleted) expired, \(stats.cap_deleted) over quota"
                    : "Nothing to prune"
            )
        }
    }

    func clearAll() {
        guard let engine else { return }
        let deleted = draftback_clear_all(engine)
        iconCache.removeAll()
        refreshStorageStats()
        refreshDrafts()
        showSettingsHint("Cleared \(deleted) drafts")
    }

    func requestAccessibility() {
        _ = draftback_request_accessibility()
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
            NSWorkspace.shared.open(url)
        }
        refreshStatus()
    }

    func requestInputMonitoring() {
        _ = CGRequestListenEventAccess()
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent") {
            NSWorkspace.shared.open(url)
        }
        refreshStatus()
    }

    func resetAccessibilityPermission() {
        let bundleId = Bundle.main.bundleIdentifier ?? "com.draftback.app"
        runTool("/usr/bin/tccutil", ["reset", "Accessibility", bundleId])
        requestAccessibility()
    }

    func resetInputMonitoringPermission() {
        let bundleId = Bundle.main.bundleIdentifier ?? "com.draftback.app"
        runTool("/usr/bin/tccutil", ["reset", "ListenEvent", bundleId])
        requestInputMonitoring()
    }

    func uninstallCompletely() {
        onOpenAtLoginChange?(false)

        pollTimer?.invalidate()
        pollTimer = nil
        if let eng = engine {
            draftback_engine_free(eng)
            engine = nil
        }

        let bundleId = Bundle.main.bundleIdentifier ?? "com.draftback.app"
        UserDefaults.standard.removeObject(forKey: Self.onboardingKey)
        UserDefaults.standard.removeObject(forKey: Self.onboardingStepKey)
        UserDefaults.standard.removePersistentDomain(forName: bundleId)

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

        NSApp.terminate(nil)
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

    func relaunchApp() {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/bin/sh")
        if Bundle.main.bundlePath.hasSuffix(".app") {
            proc.arguments = ["-c", "sleep 0.3 && /usr/bin/open -n \"$1\"", "_", Bundle.main.bundlePath]
        } else if let execPath = Bundle.main.executablePath ?? CommandLine.arguments.first {
            proc.arguments = ["-c", "sleep 0.3 && \"$1\" --open", "_", execPath]
        } else {
            return
        }
        try? proc.run()
        NSApp.terminate(nil)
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

    func copySelectedAndNotify() -> Bool {
        guard let item = drafts.first(where: { $0.id == selectedDraftID }) else { return false }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(item.text, forType: .string)
        showToast("Copied")
        return true
    }

    func copyDiagnostics() {
        let diag = [
            "app: draftback v0.1.2 (macOS)",
            "os: macOS \(ProcessInfo.processInfo.operatingSystemVersionString)",
            "accessibility: \(status.accessibility)",
            "input_monitoring: \(status.input_monitoring)",
            "store_ready: \(status.store_ready)",
            "drafts: \(storageStats.draft_count)",
            "db_bytes: \(storageStats.db_file_bytes)",
        ].joined(separator: "\n")
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(diag, forType: .string)
        showToast("Diagnostics copied")
    }

    func appIcon(bundleId: String?) -> NSImage? {
        guard let bundleId, !bundleId.isEmpty else { return nil }
        if let cached = iconCache[bundleId] {
            return cached
        }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId) else {
            return nil
        }
        let img = NSWorkspace.shared.icon(forFile: url.path)
        img.size = NSSize(width: 18, height: 18)
        if iconCache.count >= 64 {
            iconCache.removeAll()
        }
        iconCache[bundleId] = img
        return img
    }

    func moveSelection(delta: Int) {
        guard !drafts.isEmpty else { return }
        let currentIdx = drafts.firstIndex(where: { $0.id == selectedDraftID }) ?? 0
        let nextIdx = max(0, min(drafts.count - 1, currentIdx + delta))
        selectedDraftID = drafts[nextIdx].id
    }

    private func showSettingsHint(_ text: String) {
        settingsHint = text
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(2.2))
            if self.settingsHint == text {
                self.settingsHint = ""
            }
        }
    }

    private func showToast(_ text: String) {
        toastMessage = text
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(1.4))
            if self.toastMessage == text {
                self.toastMessage = nil
            }
        }
    }
}

func resolveProjectAsset(_ name: String) -> URL? {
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
