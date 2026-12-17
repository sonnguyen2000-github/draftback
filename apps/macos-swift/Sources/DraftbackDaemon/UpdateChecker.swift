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
    var installProgress: Double = 0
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
    var autoUpdateEnabled: (() -> Bool)?
    private var autoInstallScheduled = false
    private(set) var info: UpdateInfo

    init() {
        defaults = UserDefaults(suiteName: "com.draftback.app") ?? .standard
        let bundleVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        let current = (bundleVersion?.isEmpty == false ? bundleVersion! : "0.1.2")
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
        info.installProgress = 0
        info.installStage = "Preparing update…"
        notify()

        if let brewPath = UpdateInstallTools.detectBrew() {
            let onStage: @Sendable (String, Double) -> Void = { [weak self] stage, progress in
                Task { @MainActor [weak self] in
                    self?.setInstallStage(stage, progress: progress)
                }
            }
            let targetAppPath = Bundle.main.bundlePath
            installTask = Task { [weak self] in
                let error = await Task.detached {
                    UpdateInstallTools.runBrewUpgrade(
                        brewPath: brewPath,
                        expectedVersion: latest,
                        targetAppPath: targetAppPath,
                        onStage: onStage
                    )
                }.value
                self?.finishInstall(error: error)
            }
        } else {
            installTask = Task { [weak self] in
                await self?.runDirectDMGInstall(version: latest)
            }
        }
    }

    func considerAutoInstall() {
        guard autoUpdateEnabled?() == true,
              !info.isInstalling,
              !info.isChecking,
              info.updateAvailable else {
            return
        }
        guard !autoInstallScheduled else { return }
        autoInstallScheduled = true
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(1.5))
            guard let self else { return }
            self.autoInstallScheduled = false
            guard self.autoUpdateEnabled?() == true,
                  !self.info.isInstalling,
                  !self.info.isChecking,
                  self.info.updateAvailable else {
                return
            }
            self.installUpdate()
        }
    }

    private func setInstallStage(_ stage: String, progress: Double) {
        let clamped = max(0, min(1, progress))
        if info.installStage == stage && abs(info.installProgress - clamped) < 0.01 {
            return
        }
        info.installStage = stage
        info.installProgress = clamped
        notify()
    }

    private func performCheck() async {
        defer {
            info.isChecking = false
            info.lastCheckedAt = Date()
            persist()
            notify()
            considerAutoInstall()
        }

        // Use the public releases/latest redirect instead of api.github.com:
        // the unauthenticated API is limited to 60 requests/hour per IP, while
        // the redirect is not rate-limited and resolves to /releases/tag/vX.Y.Z.
        var components = URLComponents(string: "https://github.com/sonnguyen2000-github/draftback/releases/latest")
        components?.queryItems = [
            URLQueryItem(name: "cb", value: String(Int(Date().timeIntervalSince1970 * 1000))),
        ]
        guard let url = components?.url else {
            info.lastError = "Invalid update URL"
            return
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.setValue("Draftback-macOS", forHTTPHeaderField: "User-Agent")

        do {
            let (_, response) = try await URLSession.shared.data(for: request)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                info.lastError = "GitHub returned an unexpected response"
                return
            }
            let finalURL = response.url ?? url
            let pathComponents = finalURL.pathComponents
            guard let tagIndex = pathComponents.firstIndex(of: "tag"), tagIndex + 1 < pathComponents.count else {
                info.lastError = "Could not determine latest release version"
                return
            }
            let tag = pathComponents[tagIndex + 1].trimmingCharacters(in: .whitespacesAndNewlines)
            let version = (tag.hasPrefix("v") || tag.hasPrefix("V")) ? String(tag.dropFirst()) : tag
            guard !version.isEmpty else {
                info.lastError = "Missing release version"
                return
            }
            info.latestVersion = version
            info.releaseURL = "https://github.com/sonnguyen2000-github/draftback/releases/tag/\(tag)"
            info.lastError = nil
        } catch is CancellationError {
            return
        } catch {
            info.lastError = error.localizedDescription
        }
    }

    private func runDirectDMGInstall(version: String) async {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory.appendingPathComponent("draftback-update-\(UUID().uuidString)")
        let mountDir = tempDir.appendingPathComponent("mnt").path
        let targetApp = Bundle.main.bundlePath
        let stagingApp = "\(targetApp).update-new"
        var mounted = false

        func cleanup() async {
            if mounted {
                await Task.detached { UpdateInstallTools.detachDMG(mountDir: mountDir) }.value
                mounted = false
            }
            try? fm.removeItem(at: tempDir)
            if stagingApp != targetApp {
                try? fm.removeItem(atPath: stagingApp)
            }
        }

        do {
            try fm.createDirectory(at: tempDir, withIntermediateDirectories: true)

            let base = "https://github.com/sonnguyen2000-github/draftback/releases/download/v\(version)"
            let dmgName = "Draftback-v\(version)-macos-arm64.dmg"
            guard let dmgURL = URL(string: "\(base)/\(dmgName)"),
                  let shaURL = URL(string: "\(base)/\(dmgName).sha256") else {
                throw UpdateInstallError(message: "Invalid release download URL")
            }

            setInstallStage("Downloading v\(version)…", progress: 0.04)
            let dmgPath = tempDir.appendingPathComponent(dmgName)
            let onProgress: @Sendable (Double) -> Void = { [weak self] fraction in
                Task { @MainActor [weak self] in
                    self?.setInstallStage("Downloading v\(version)…", progress: 0.04 + fraction * 0.48)
                }
            }
            let downloader = ProgressDownloader(
                destination: dmgPath,
                timeout: 120,
                onProgress: onProgress
            )
            _ = try await downloader.download(from: dmgURL)

            setInstallStage("Downloading checksum…", progress: 0.54)
            let shaData = try await fetchData(shaURL, timeout: 30)
            guard let shaText = String(data: shaData, encoding: .utf8),
                  let expectedHash = shaText
                    .split(whereSeparator: { $0 == " " || $0 == "\n" || $0 == "\t" || $0 == "\r" })
                    .first.map(String.init) else {
                throw UpdateInstallError(message: "Invalid checksum file")
            }

            setInstallStage("Verifying checksum…", progress: 0.58)
            let actualHash = await Task.detached {
                UpdateInstallTools.sha256Hex(of: dmgPath.path)
            }.value
            guard let actualHash, actualHash.lowercased() == expectedHash.lowercased() else {
                throw UpdateInstallError(message: "Checksum mismatch — download discarded")
            }

            setInstallStage("Extracting disk image…", progress: 0.66)
            let mountErr = await Task.detached {
                UpdateInstallTools.mountDMG(dmgPath: dmgPath.path, mountDir: mountDir)
            }.value
            if let mountErr { throw UpdateInstallError(message: mountErr) }
            mounted = true

            setInstallStage("Verifying app signature…", progress: 0.74)
            let sourceApp = "\(mountDir)/Draftback.app"
            let verifyErr = await Task.detached {
                UpdateInstallTools.verifyMountedApp(sourceApp: sourceApp, expectedVersion: version)
            }.value
            if let verifyErr { throw UpdateInstallError(message: verifyErr) }

            setInstallStage("Copying Draftback.app…", progress: 0.80)
            let copyErr = await Task.detached {
                UpdateInstallTools.copyApp(sourceApp: sourceApp, stagingPath: stagingApp)
            }.value
            if let copyErr { throw UpdateInstallError(message: copyErr) }

            setInstallStage("Preparing installation…", progress: 0.86)
            await Task.detached { UpdateInstallTools.detachDMG(mountDir: mountDir) }.value
            mounted = false

            setInstallStage("Installing update…", progress: 0.90)
            let swapErr = await Task.detached {
                UpdateInstallTools.swapApp(targetAppPath: targetApp, stagingPath: stagingApp)
            }.value
            if let swapErr { throw UpdateInstallError(message: swapErr) }

            setInstallStage("Cleaning up downloaded files…", progress: 0.96)
            await cleanup()
            finishInstall(error: nil)
        } catch {
            await cleanup()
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
            info.installProgress = 0
            info.installError = error
            notify()
            return
        }
        info.installStage = "Restarting…"
        info.installProgress = 1
        notify()
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(700))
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

nonisolated final class ProgressDownloader: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let destination: URL
    private let timeout: TimeInterval
    private let onProgress: @Sendable (Double) -> Void
    nonisolated(unsafe) private var continuation: CheckedContinuation<URL, Error>?
    nonisolated(unsafe) private var finishedLocation: URL?
    nonisolated(unsafe) private var responseError: Error?
    nonisolated(unsafe) private var movedError: Error?

    nonisolated(unsafe) private lazy var session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = timeout
        config.timeoutIntervalForResource = timeout
        return URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }()

    init(
        destination: URL,
        timeout: TimeInterval,
        onProgress: @escaping @Sendable (Double) -> Void
    ) {
        self.destination = destination
        self.timeout = timeout
        self.onProgress = onProgress
    }

    func download(from url: URL) async throws -> URL {
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.setValue("Draftback-macOS", forHTTPHeaderField: "User-Agent")
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            session.downloadTask(with: request).resume()
        }
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didWriteData bytesWritten: Int64,
        totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        guard totalBytesExpectedToWrite > 0 else { return }
        let fraction = Double(totalBytesWritten) / Double(totalBytesExpectedToWrite)
        onProgress(max(0, min(1, fraction)))
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didFinishDownloadingTo location: URL
    ) {
        if let http = downloadTask.response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
            responseError = UpdateInstallError(message: "Download failed (HTTP \(http.statusCode))")
            return
        }
        do {
            let fm = FileManager.default
            try? fm.removeItem(at: destination)
            try fm.moveItem(at: location, to: destination)
            finishedLocation = destination
        } catch {
            movedError = error
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        defer {
            session.finishTasksAndInvalidate()
        }
        guard let continuation else { return }
        self.continuation = nil
        if let error {
            continuation.resume(throwing: error)
        } else if let responseError {
            continuation.resume(throwing: responseError)
        } else if let movedError {
            continuation.resume(throwing: movedError)
        } else if let finishedLocation {
            continuation.resume(returning: finishedLocation)
        } else {
            continuation.resume(throwing: UpdateInstallError(message: "Download did not finish"))
        }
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

    static func runStreaming(
        _ executable: String,
        _ args: [String],
        environment additions: [String: String] = [:],
        onLine: @escaping @Sendable (String) -> Void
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
        let handle = pipe.fileHandleForReading
        var captured = ""
        var pending = Data()
        while true {
            let chunk = (try? handle.read(upToCount: 4096)) ?? nil
            if let chunk, !chunk.isEmpty {
                pending.append(chunk)
                while let newline = pending.firstIndex(of: 0x0A) {
                    let lineData = pending.prefix(upTo: newline)
                    pending.removeSubrange(...newline)
                    let line = String(data: lineData, encoding: .utf8) ?? ""
                    captured += line + "\n"
                    onLine(line)
                }
            } else {
                break
            }
        }
        if !pending.isEmpty {
            let line = String(data: pending, encoding: .utf8) ?? ""
            captured += line
            onLine(line)
        }
        proc.waitUntilExit()
        return RunResult(status: proc.terminationStatus, output: captured)
    }

    static func tail(_ text: String, limit: Int = 400) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > limit else { return trimmed }
        return "…" + String(trimmed.suffix(limit))
    }

    static func runBrewUpgrade(
        brewPath: String,
        expectedVersion: String,
        targetAppPath: String,
        onStage: @escaping @Sendable (String, Double) -> Void
    ) -> String? {
        let env = [
            "HOMEBREW_NO_AUTO_UPDATE": "1",
            "HOMEBREW_NO_ENV_HINTS": "1",
            "HOMEBREW_NO_INSTALL_CLEANUP": "1",
            "NONINTERACTIVE": "1",
        ]

        onStage("Updating Homebrew metadata…", 0.08)
        // Unrelated broken/untrusted taps can make global `brew update` abort
        // before refreshing our tap, so update only our tap repository first.
        let prefix = URL(fileURLWithPath: brewPath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .path
        let tapPath = "\(prefix)/Library/Taps/sonnguyen2000-github/homebrew-tap"
        var update = RunResult(status: 0, output: "")
        if FileManager.default.fileExists(atPath: tapPath) {
            update = run(brewPath, ["update-reset", tapPath], environment: env)
        } else {
            update = run(brewPath, ["update", "--quiet"], environment: env)
        }

        onStage("Downloading via Homebrew…", 0.25)
        let onLine: @Sendable (String) -> Void = { line in
            let lower = line.lowercased()
            if lower.contains("fetching") || lower.contains("downloading") {
                onStage("Downloading via Homebrew…", 0.35)
            } else if lower.contains("upgrading") || lower.contains("installing") {
                onStage("Extracting & installing via Homebrew…", 0.55)
            } else if lower.contains("backing up") || lower.contains("removing app") {
                onStage("Replacing Draftback.app…", 0.72)
            } else if lower.contains("moving app") {
                onStage("Installing new version…", 0.84)
            } else if lower.contains("purging") || lower.contains("cleanup") {
                onStage("Cleaning up old files…", 0.93)
            }
        }
        let upgrade = runStreaming(
            brewPath,
            ["upgrade", "--cask", "draftback"],
            environment: env,
            onLine: onLine
        )
        if !upgrade.ok {
            let detail = tail(upgrade.output.isEmpty ? update.output : upgrade.output)
            return "Homebrew upgrade failed: \(detail)"
        }

        let versionRes = run("/usr/libexec/PlistBuddy", [
            "-c", "Print :CFBundleShortVersionString", "\(targetAppPath)/Contents/Info.plist",
        ])
        let installedVersion = versionRes.output.trimmingCharacters(in: .whitespacesAndNewlines)
        guard versionRes.ok, installedVersion == expectedVersion else {
            let detail = tail(update.output)
            let hint = detail.isEmpty ? "" : " (\(detail))"
            return "Homebrew did not upgrade to v\(expectedVersion) (found v\(installedVersion.isEmpty ? "?" : installedVersion))\(hint)"
        }

        onStage("Cleaning up downloaded files…", 0.96)
        _ = run(brewPath, ["cleanup", "--prune=all", "draftback"], environment: env)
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

    static func mountDMG(dmgPath: String, mountDir: String) -> String? {
        let fm = FileManager.default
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
        return nil
    }

    static func detachDMG(mountDir: String) {
        _ = run("/usr/bin/hdiutil", ["detach", mountDir, "-force", "-quiet"])
    }

    static func verifyMountedApp(sourceApp: String, expectedVersion: String) -> String? {
        let fm = FileManager.default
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
        return nil
    }

    static func copyApp(sourceApp: String, stagingPath: String) -> String? {
        let fm = FileManager.default
        try? fm.removeItem(atPath: stagingPath)
        let ditto = run("/usr/bin/ditto", [sourceApp, stagingPath])
        guard ditto.ok else {
            return "Failed to copy update: \(tail(ditto.output))"
        }
        _ = run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", stagingPath])
        return nil
    }

    static func swapApp(targetAppPath: String, stagingPath: String) -> String? {
        let fm = FileManager.default
        guard targetAppPath.hasSuffix(".app") else {
            return "Auto-update requires Draftback.app bundle"
        }
        let targetParent = URL(fileURLWithPath: targetAppPath).deletingLastPathComponent().path
        guard fm.isWritableFile(atPath: targetParent) else {
            return "No write permission for \(targetParent)"
        }
        let backupPath = "\(targetAppPath).update-old"
        try? fm.removeItem(atPath: backupPath)
        do {
            try fm.moveItem(atPath: targetAppPath, toPath: backupPath)
        } catch {
            return "Cannot replace app: \(error.localizedDescription)"
        }
        do {
            try fm.moveItem(atPath: stagingPath, toPath: targetAppPath)
        } catch {
            try? fm.moveItem(atPath: backupPath, toPath: targetAppPath)
            return "Cannot install update: \(error.localizedDescription)"
        }
        try? fm.removeItem(atPath: backupPath)
        return nil
    }
}
