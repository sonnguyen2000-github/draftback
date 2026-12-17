import AppKit
import Foundation

struct UpdateInfo: Equatable {
    var currentVersion: String
    var latestVersion: String?
    var releaseURL: String?
    var lastCheckedAt: Date?
    var isChecking: Bool = false
    var lastError: String?
    var isInstalling: Bool = false
    var installStage: String?
    var installError: String?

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

struct UpdateInstallError: Error {
    let message: String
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
    private var installTask: Task<Void, Never>?

    var onChange: ((UpdateInfo) -> Void)?
    var onRequestRelaunch: (() -> Void)?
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
        installTask?.cancel()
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
        guard !info.isChecking, !info.isInstalling else { return }
        info.isChecking = true
        info.lastError = nil
        notify()
        checkTask = Task { [weak self] in
            await self?.performCheck()
        }
    }

    func installUpdate() {
        guard !info.isInstalling, !info.isChecking else { return }
        guard info.updateAvailable, let latest = info.latestVersion else {
            info.installError = "No update available"
            notify()
            return
        }
        info.isInstalling = true
        info.installError = nil
        info.installStage = "Preparing update…"
        notify()

        if let brewPath = UpdateInstallTools.detectBrew() {
            info.installStage = "Updating via Homebrew…"
            notify()
            installTask = Task { [weak self] in
                let error = await Task.detached {
                    UpdateInstallTools.runBrewUpgrade(brewPath: brewPath)
                }.value
                self?.finishInstall(error: error)
            }
        } else {
            info.installStage = "Downloading v\(latest)…"
            notify()
            installTask = Task { [weak self] in
                await self?.runDirectDMGInstall(version: latest)
            }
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

    private func runDirectDMGInstall(version: String) async {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("draftback-update-\(UUID().uuidString)")
        do {
            try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

            let base = "https://github.com/sonnguyen2000-github/draftback/releases/download/v\(version)"
            let dmgName = "Draftback-v\(version)-macos-arm64.dmg"
            guard let dmgURL = URL(string: "\(base)/\(dmgName)"),
                  let shaURL = URL(string: "\(base)/\(dmgName).sha256") else {
                throw UpdateInstallError(message: "Invalid release download URL")
            }

            let dmgData = try await fetchData(dmgURL, timeout: 120)
            let shaData = try await fetchData(shaURL, timeout: 30)
            guard let shaText = String(data: shaData, encoding: .utf8),
                  let expectedHash = shaText
                    .split(whereSeparator: { $0 == " " || $0 == "\n" || $0 == "\t" || $0 == "\r" })
                    .first.map(String.init) else {
                throw UpdateInstallError(message: "Invalid checksum file")
            }

            let dmgPath = tempDir.appendingPathComponent(dmgName)
            try dmgData.write(to: dmgPath, options: .atomic)

            info.installStage = "Verifying v\(version)…"
            notify()
            let actualHash = await Task.detached {
                UpdateInstallTools.sha256Hex(of: dmgPath.path)
            }.value
            guard let actualHash, actualHash.lowercased() == expectedHash.lowercased() else {
                throw UpdateInstallError(message: "Checksum mismatch — download discarded")
            }

            info.installStage = "Installing v\(version)…"
            notify()
            let target = Bundle.main.bundlePath
            let error = await Task.detached {
                UpdateInstallTools.installFromDMG(
                    dmgPath: dmgPath.path,
                    expectedVersion: version,
                    targetAppPath: target,
                    tempDir: tempDir.path
                )
            }.value
            try? FileManager.default.removeItem(at: tempDir)
            finishInstall(error: error)
        } catch {
            try? FileManager.default.removeItem(at: tempDir)
            finishInstall(error: error.localizedDescription)
        }
    }

    private func fetchData(_ url: URL, timeout: TimeInterval) async throws -> Data {
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.setValue("Draftback-macOS", forHTTPHeaderField: "User-Agent")
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            throw UpdateInstallError(message: "Download failed (HTTP \(code))")
        }
        return data
    }

    private func finishInstall(error: String?) {
        if let error {
            info.isInstalling = false
            info.installStage = nil
            info.installError = error
            notify()
            return
        }
        info.installStage = "Restarting…"
        notify()
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(500))
            self?.onRequestRelaunch?()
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

nonisolated final class UpdateInstallTools {
    static func detectBrew() -> String? {
        let fm = FileManager.default
        for brew in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
            guard fm.isExecutableFile(atPath: brew) else { continue }
            let prefix = URL(fileURLWithPath: brew)
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .path
            if fm.fileExists(atPath: "\(prefix)/Caskroom/draftback") {
                return brew
            }
        }
        return nil
    }

    struct RunResult {
        let status: Int32
        let output: String
        var ok: Bool { status == 0 }
    }

    static func run(
        _ executable: String,
        _ args: [String],
        environment additions: [String: String] = [:]
    ) -> RunResult {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: executable)
        proc.arguments = args
        var env = ProcessInfo.processInfo.environment
        for (key, value) in additions {
            env[key] = value
        }
        proc.environment = env
        proc.standardInput = FileHandle.nullDevice
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = pipe
        do {
            try proc.run()
        } catch {
            return RunResult(status: 1, output: error.localizedDescription)
        }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()
        return RunResult(status: proc.terminationStatus, output: String(data: data, encoding: .utf8) ?? "")
    }

    static func tail(_ text: String, limit: Int = 400) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > limit else { return trimmed }
        return "…" + String(trimmed.suffix(limit))
    }

    static func runBrewUpgrade(brewPath: String) -> String? {
        let env = [
            "HOMEBREW_NO_AUTO_UPDATE": "1",
            "HOMEBREW_NO_ENV_HINTS": "1",
            "HOMEBREW_NO_INSTALL_CLEANUP": "1",
            "NONINTERACTIVE": "1",
        ]
        let update = run(brewPath, ["update", "--quiet"], environment: env)
        if !update.ok {
            return "Homebrew update failed: \(tail(update.output))"
        }
        let upgrade = run(brewPath, ["upgrade", "--cask", "draftback"], environment: env)
        if !upgrade.ok {
            return "Homebrew upgrade failed: \(tail(upgrade.output))"
        }
        return nil
    }

    static func sha256Hex(of path: String) -> String? {
        let res = run("/usr/bin/shasum", ["-a", "256", path])
        guard res.ok else { return nil }
        return res.output.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(separator: " ")
            .first
            .map(String.init)
    }

    static func installFromDMG(
        dmgPath: String,
        expectedVersion: String,
        targetAppPath: String,
        tempDir: String
    ) -> String? {
        let fm = FileManager.default
        guard targetAppPath.hasSuffix(".app") else {
            return "Auto-update requires Draftback.app bundle"
        }
        let targetParent = URL(fileURLWithPath: targetAppPath).deletingLastPathComponent().path
        guard fm.isWritableFile(atPath: targetParent) else {
            return "No write permission for \(targetParent)"
        }

        let mountDir = "\(tempDir)/mnt"
        let stagingPath = "\(targetAppPath).update-new"
        let backupPath = "\(targetAppPath).update-old"
        var mounted = false

        defer {
            if mounted {
                _ = run("/usr/bin/hdiutil", ["detach", mountDir, "-force", "-quiet"])
            }
        }

        do {
            try fm.createDirectory(atPath: mountDir, withIntermediateDirectories: true)
        } catch {
            return "Cannot create mount directory: \(error.localizedDescription)"
        }

        let attach = run("/usr/bin/hdiutil", [
            "attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", mountDir, dmgPath,
        ])
        guard attach.ok else {
            return "Failed to mount update disk image: \(tail(attach.output))"
        }
        mounted = true

        let sourceApp = "\(mountDir)/Draftback.app"
        guard fm.fileExists(atPath: sourceApp) else {
            return "Update disk image does not contain Draftback.app"
        }

        let versionRes = run("/usr/libexec/PlistBuddy", [
            "-c", "Print :CFBundleShortVersionString", "\(sourceApp)/Contents/Info.plist",
        ])
        guard versionRes.ok else {
            return "Cannot read update version"
        }
        let foundVersion = versionRes.output.trimmingCharacters(in: .whitespacesAndNewlines)
        guard foundVersion == expectedVersion else {
            return "Update version mismatch (expected \(expectedVersion), got \(foundVersion))"
        }

        let verify = run("/usr/bin/codesign", ["--verify", "--deep", "--strict", sourceApp])
        guard verify.ok else {
            return "Update signature verification failed: \(tail(verify.output))"
        }

        try? fm.removeItem(atPath: stagingPath)
        try? fm.removeItem(atPath: backupPath)
        let ditto = run("/usr/bin/ditto", [sourceApp, stagingPath])
        guard ditto.ok else {
            return "Failed to copy update: \(tail(ditto.output))"
        }
        _ = run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", stagingPath])

        _ = run("/usr/bin/hdiutil", ["detach", mountDir, "-quiet"])
        mounted = false

        do {
            try fm.moveItem(atPath: targetAppPath, toPath: backupPath)
        } catch {
            try? fm.removeItem(atPath: stagingPath)
            return "Cannot replace app: \(error.localizedDescription)"
        }
        do {
            try fm.moveItem(atPath: stagingPath, toPath: targetAppPath)
        } catch {
            try? fm.moveItem(atPath: backupPath, toPath: targetAppPath)
            try? fm.removeItem(atPath: stagingPath)
            return "Cannot install update: \(error.localizedDescription)"
        }
        try? fm.removeItem(atPath: backupPath)
        return nil
    }
}
