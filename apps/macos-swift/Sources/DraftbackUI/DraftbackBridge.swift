import AppKit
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
    var auto_update: Bool = false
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
    private let client: IPCClient
    private var pollTimer: Timer?
    private var lastRevision: UInt64 = 0
    private var iconCache: [String: NSImage] = [:]

    var status = AppStatus(
        accessibility: true,
        input_monitoring: true,
        store_ready: true,
        store_error: nil,
        paused: false,
        shortcut: "Cmd+Shift+D"
    )
    var drafts: [DraftItem] = []
    var selectedDraftID: Int64?
    var searchQuery: String = ""
    var decodeMode: DecodeMode = .auto
    var activeTab: AppTab = .drafts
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
            open_at_login: false,
            auto_update: false,
            theme: .system,
            fallback_decoder: .auto
        )
    )
    var settings = StorageSettings(
        ttl_hours: 48,
        max_disk_mb: 50,
        max_ram_cache_mb: 16,
        ignore_option_shortcuts: true,
        show_advanced: false,
        show_dock_icon: false,
        open_at_login: false,
        auto_update: false,
        theme: .system,
        fallback_decoder: .auto
    )
    var settingsHint: String = ""
    var toastMessage: String?

    var currentVersion: String = "0.1.0"
    var updateAvailable: Bool = false
    var latestVersion: String = ""
    var releaseURL: String = ""
    var onShowDockIconChange: ((Bool) -> Void)?
    private var lastNotifiedShowDockIcon: Bool?

    var updateChecking: Bool = false
    var updateError: String = ""
    var updateInstalling: Bool = false
    var updateStage: String = ""
    var updateProgress: Double = 0
    var updateInstallError: String = ""

    private var permissionPollTick: Int = 0
    private var lastAppliedTheme: ThemePreference?

    var needsOnboarding: Bool = false
    var onboardingStep: Int = 0
    var engineStarted: Bool = false

    init(socketPath: String) {
        self.client = IPCClient(socketPath: socketPath)
        refreshStateFromDaemon()
        applyTheme()
        if !needsOnboarding {
            refreshDrafts()
        }
    }

    isolated deinit {
        pollTimer?.invalidate()
    }

    private func applyUpdateFields(_ res: [String: Any]) {
        if let version = res["current_version"] as? String, !version.isEmpty {
            currentVersion = version
        }
        if let available = res["update_available"] as? Bool {
            updateAvailable = available
        }
        if let latest = res["latest_version"] as? String {
            latestVersion = latest
        }
        if let url = res["release_url"] as? String {
            releaseURL = url
        }
        if let checking = res["update_checking"] as? Bool {
            updateChecking = checking
        }
        if let error = res["update_error"] as? String {
            updateError = error
        }
        if let installing = res["update_installing"] as? Bool {
            updateInstalling = installing
        }
        if let stage = res["update_stage"] as? String {
            updateStage = stage
        }
        if let progress = res["update_progress"] as? NSNumber {
            updateProgress = progress.doubleValue
        }
        if let installError = res["update_install_error"] as? String {
            updateInstallError = installError
        }
    }

    private func requestWindowRefocus() {
        NotificationCenter.default.post(name: Notification.Name("com.draftback.ui.refocus"), object: nil)
    }

    private func refreshStateFromDaemon() {
        guard let res = client.call("get_state") else { return }
        applyUpdateFields(res)
        engineStarted = (res["engine_started"] as? Bool) ?? engineStarted
        needsOnboarding = (res["needs_onboarding"] as? Bool) ?? needsOnboarding
        onboardingStep = (res["onboarding_step"] as? Int) ?? onboardingStep
        if let revNum = res["revision"] as? NSNumber {
            lastRevision = revNum.uint64Value
        }
        if let statusStr = res["status_json"] as? String,
           let data = statusStr.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(AppStatus.self, from: data) {
            status = decoded
        }
        if let statsStr = res["stats_json"] as? String,
           let data = statsStr.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(StorageStats.self, from: data) {
            storageStats = decoded
            settings = decoded.settings
            notifyShowDockIconPreference()
        }
    }

    private func notifyShowDockIconPreference() {
        let showDock = settings.show_dock_icon
        if lastNotifiedShowDockIcon == showDock { return }
        lastNotifiedShowDockIcon = showDock
        onShowDockIconChange?(showDock)
    }

    func startEngine() {
        _ = client.call("start_engine")
        engineStarted = true
        refreshAll()
        applyTheme()
        requestWindowRefocus()
    }

    func setOnboardingStep(_ step: Int) {
        let clamped = min(max(step, 0), 2)
        onboardingStep = clamped
        _ = client.call("set_onboarding_step", params: ["step": clamped])
        requestWindowRefocus()
    }

    func completeOnboarding() {
        _ = client.call("complete_onboarding")
        engineStarted = true
        onboardingStep = 0
        needsOnboarding = false
        setWindowVisible(true)
        requestWindowRefocus()
    }

    func setWindowVisible(_ visible: Bool) {
        pollTimer?.invalidate()
        pollTimer = nil
        guard visible else { return }

        refreshAll()
        pollTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.checkRevision()
            }
        }
    }

    private func checkRevision() {
        guard let res = client.call("poll_revision") else { return }
        applyUpdateFields(res)
        guard engineStarted, let revNum = res["revision"] as? NSNumber else { return }
        let rev = revNum.uint64Value
        if rev != lastRevision {
            lastRevision = rev
            refreshStateFromDaemon()
            refreshDrafts()
        } else if !status.accessibility || !status.input_monitoring {
            permissionPollTick += 1
            if permissionPollTick % 3 == 0 {
                refreshStateFromDaemon()
            }
        }
    }

    func refreshAll() {
        refreshStateFromDaemon()
        refreshDrafts()
    }

    func refreshStatus() {
        refreshStateFromDaemon()
    }

    func refreshDrafts() {
        guard engineStarted,
              let res = client.call("search_drafts", params: [
                  "query": searchQuery,
                  "mode": decodeMode.rawValue,
                  "limit": 60,
              ]),
              let draftsStr = res["drafts_json"] as? String,
              let data = draftsStr.data(using: .utf8),
              let decoded = try? JSONDecoder().decode([DraftItem].self, from: data) else {
            return
        }
        drafts = decoded
        if let sel = selectedDraftID, decoded.contains(where: { $0.id == sel }) {
            return
        }
        selectedDraftID = decoded.first?.id
    }

    func refreshStorageStats() {
        refreshStateFromDaemon()
    }

    func saveSettings(hint: String = "Saved") {
        guard let encoded = try? JSONEncoder().encode(settings),
              let json = String(data: encoded, encoding: .utf8) else { return }

        let prevFallback = settings.fallback_decoder
        let prevAdvanced = settings.show_advanced

        if let res = client.call("update_settings", params: ["settings_json": json]),
           let statsStr = res["stats_json"] as? String,
           let data = statsStr.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(StorageStats.self, from: data) {
            storageStats = decoded
            if decoded.settings != settings {
                settings = decoded.settings
            }
        }
        applyTheme()
        if prevFallback != settings.fallback_decoder || prevAdvanced != settings.show_advanced {
            refreshDrafts()
        }
        notifyShowDockIconPreference()
        showSettingsHint(hint)
        requestWindowRefocus()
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
    }

    func togglePause() {
        _ = client.call("toggle_pause")
        refreshStateFromDaemon()
    }

    func pruneNow() {
        guard let res = client.call("prune_now"),
              let pruneStr = res["prune_json"] as? String,
              let data = pruneStr.data(using: .utf8),
              let stats = try? JSONDecoder().decode(PruneStats.self, from: data) else {
            return
        }
        refreshAll()
        let total = stats.expired_deleted + stats.cap_deleted
        showSettingsHint(
            total > 0
                ? "Pruned \(stats.expired_deleted) expired, \(stats.cap_deleted) over quota"
                : "Nothing to prune"
        )
    }

    func clearAll() {
        guard let res = client.call("clear_all"),
              let deleted = res["deleted"] as? Int else { return }
        refreshAll()
        showSettingsHint("Cleared \(deleted) draft(s)")
    }

    func requestAccessibility() {
        _ = client.call("request_accessibility")
        refreshStateFromDaemon()
    }

    func requestInputMonitoring() {
        _ = client.call("request_input_monitoring")
        refreshStateFromDaemon()
    }

    func resetAccessibilityPermission() {
        _ = client.call("reset_accessibility")
        refreshStateFromDaemon()
    }

    func resetInputMonitoringPermission() {
        _ = client.call("reset_input_monitoring")
        refreshStateFromDaemon()
    }

    func checkForUpdate() {
        updateChecking = true
        updateError = ""
        _ = client.call("check_for_update")
    }

    func installUpdate() {
        updateInstallError = ""
        _ = client.call("install_update")
    }

    func openUpdate() {
        _ = client.call("open_update")
    }

    func uninstallCompletely() {
        _ = client.call("uninstall")
        NSApp.terminate(nil)
    }

    func relaunchApp() {
        _ = client.call("relaunch_app")
        NSApp.terminate(nil)
    }

    func quitApp() {
        _ = client.call("quit_app")
        NSApp.terminate(nil)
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
            "app: draftback v\(currentVersion) (macOS)",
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
    let helperResources = Bundle.main.executableURL?
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("Resources/\(name)")
    let candidates = [
        Bundle.main.resourceURL?.appendingPathComponent(name),
        helperResources,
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
