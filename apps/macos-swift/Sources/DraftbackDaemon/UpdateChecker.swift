import AppKit
import Foundation

struct UpdateInfo: Equatable {
    var currentVersion: String
    var latestVersion: String?
    var releaseURL: String?
    var lastCheckedAt: Date?
    var isChecking: Bool = false
    var lastError: String?

    var updateAvailable: Bool {
        guard let latestVersion else { return false }
        return Self.isNewer(latestVersion, than: currentVersion)
    }

    static func normalized(_ version: String) -> [Int] {
        let trimmed = version.trimmingCharacters(in: .whitespacesAndNewlines)
        let core = (trimmed.hasPrefix("v") || trimmed.hasPrefix("V")) ? String(trimmed.dropFirst()) : trimmed
        let numeric = core.split(separator: "-").first.map(String.init) ?? core
        return numeric.split(separator: ".").map { Int($0) ?? 0 }
    }

    static func isNewer(_ candidate: String, than current: String) -> Bool {
        let a = normalized(candidate)
        let b = normalized(current)
        let count = max(a.count, b.count)
        for i in 0..<count {
            let left = i < a.count ? a[i] : 0
            let right = i < b.count ? b[i] : 0
            if left != right { return left > right }
        }
        return false
    }
}

@MainActor
final class UpdateChecker {
    private struct GitHubRelease: Decodable {
        let tag_name: String
        let html_url: String
        let draft: Bool?
        let prerelease: Bool?
    }

    private static let latestVersionKey = "draftback.update.latestVersion"
    private static let releaseURLKey = "draftback.update.releaseURL"
    private static let lastCheckedKey = "draftback.update.lastCheckedAt"
    private static let checkInterval: TimeInterval = 6 * 60 * 60

    private let defaults: UserDefaults
    private var timer: Timer?
    private var checkTask: Task<Void, Never>?

    var onChange: ((UpdateInfo) -> Void)?
    private(set) var info: UpdateInfo

    init() {
        defaults = UserDefaults(suiteName: "com.draftback.app") ?? .standard
        let bundleVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        let current = (bundleVersion?.isEmpty == false ? bundleVersion! : "0.1.4")
        let cachedVersion = defaults.string(forKey: Self.latestVersionKey)
        let cachedURL = defaults.string(forKey: Self.releaseURLKey)
        let checkedAt = defaults.object(forKey: Self.lastCheckedKey) as? Date
        info = UpdateInfo(
            currentVersion: current,
            latestVersion: cachedVersion,
            releaseURL: cachedURL,
            lastCheckedAt: checkedAt
        )
    }

    isolated deinit {
        timer?.invalidate()
        checkTask?.cancel()
    }

    func start() {
        notify()
        scheduleLaunchCheck()
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: Self.checkInterval, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.checkNow()
            }
        }
    }

    private func scheduleLaunchCheck() {
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(2))
            self?.checkNow()
        }
    }

    func checkNow() {
        guard !info.isChecking else { return }
        info.isChecking = true
        info.lastError = nil
        notify()
        checkTask = Task { [weak self] in
            await self?.performCheck()
        }
    }

    private func performCheck() async {
        defer {
            info.isChecking = false
            info.lastCheckedAt = Date()
            persist()
            notify()
        }

        guard let url = URL(string: "https://api.github.com/repos/sonnguyen2000-github/draftback/releases/latest") else {
            info.lastError = "Invalid update URL"
            return
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("Draftback-macOS", forHTTPHeaderField: "User-Agent")

        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                info.lastError = "GitHub returned an unexpected response"
                return
            }
            let release = try JSONDecoder().decode(GitHubRelease.self, from: data)
            guard release.draft != true, release.prerelease != true else {
                info.lastError = "Latest release is a draft"
                return
            }
            let tag = release.tag_name.trimmingCharacters(in: .whitespacesAndNewlines)
            let version = (tag.hasPrefix("v") || tag.hasPrefix("V")) ? String(tag.dropFirst()) : tag
            guard !version.isEmpty else {
                info.lastError = "Missing release version"
                return
            }
            info.latestVersion = version
            info.releaseURL = release.html_url
            info.lastError = nil
        } catch is CancellationError {
            return
        } catch {
            info.lastError = error.localizedDescription
        }
    }

    private func persist() {
        if let latest = info.latestVersion {
            defaults.set(latest, forKey: Self.latestVersionKey)
        }
        if let url = info.releaseURL {
            defaults.set(url, forKey: Self.releaseURLKey)
        }
        if let checkedAt = info.lastCheckedAt {
            defaults.set(checkedAt, forKey: Self.lastCheckedKey)
        }
    }

    private func notify() {
        onChange?(info)
    }
}
