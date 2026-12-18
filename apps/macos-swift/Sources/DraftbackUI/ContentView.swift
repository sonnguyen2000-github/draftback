import AppKit
import SwiftUI

struct ContentView: View {
    @Bindable var model: DraftbackModel
    let onClose: () -> Void

    @State private var clearArmed = false
    @State private var uninstallArmed = false
    @State private var showSupport = false
    @State private var numberSaveTask: Task<Void, Never>?
    @FocusState private var searchFocused: Bool

    var body: some View {
        Group {
            if model.needsOnboarding {
                onboardingView
            } else {
                mainView
            }
        }
        .frame(minWidth: 720, minHeight: 540)
        .overlay(alignment: .bottomTrailing) {
            if let toast = model.toastMessage {
                Text(toast)
                    .font(.system(size: 12, weight: .medium))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8)
                            .strokeBorder(.separator, lineWidth: 0.5)
                    )
                    .padding(.trailing, 16)
                    .padding(.bottom, 36)
                    .transition(.opacity)
            }
        }
        .onKeyPress(.escape) {
            if !model.needsOnboarding {
                onClose()
                return .handled
            }
            return .ignored
        }
        .onAppear {
            if !model.needsOnboarding && model.activeTab == .drafts {
                searchFocused = true
            }
        }
    }

    private var mainView: some View {
        VStack(spacing: 0) {
            if !model.status.accessibility {
                permissionBanner
                Divider()
            } else if !model.status.input_monitoring {
                inputMonitoringBanner
                Divider()
            }

            Group {
                switch model.activeTab {
                case .drafts:
                    draftsView
                case .settings:
                    settingsView
                case .about:
                    aboutView
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            Divider()
            statusbar
        }
        .padding(.top, 6)
        .toolbar {
            ToolbarItem(placement: .principal) {
                Picker("", selection: $model.activeTab) {
                    ForEach(AppTab.allCases) { tab in
                        Text(tab.label).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
            }

            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    model.togglePause()
                } label: {
                    Label(
                        model.status.paused ? "Resume" : "Pause",
                        systemImage: model.status.paused ? "play.fill" : "pause.fill"
                    )
                    .labelStyle(.titleAndIcon)
                }
                .buttonStyle(.borderedProminent)
                .tint(model.status.paused ? .orange : .blue)

                Button(role: .destructive) {
                    model.quitApp()
                } label: {
                    Label("Quit", systemImage: "power")
                        .labelStyle(.titleAndIcon)
                }
                .buttonStyle(.borderedProminent)
                .tint(.red)
            }
        }
    }

    private var onboardingView: some View {
        VStack(spacing: 0) {
            Group {
                switch model.onboardingStep {
                case 0:
                    onboardingWelcomeStep
                case 1:
                    onboardingVaultStep
                default:
                    onboardingPermissionsStep
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .padding(.horizontal, 32)

            Divider()

            HStack {
                if model.onboardingStep == 0 {
                    Button("Quit") {
                        model.quitApp()
                    }
                    .buttonStyle(.bordered)
                } else {
                    Button("Back") {
                        model.setOnboardingStep(max(0, model.onboardingStep - 1))
                    }
                    .buttonStyle(.bordered)
                }

                Spacer()

                if model.onboardingStep == 0 {
                    Button("Get Started") {
                        model.setOnboardingStep(1)
                    }
                    .buttonStyle(.borderedProminent)
                } else if model.onboardingStep == 1 {
                    Button(model.engineStarted ? "Continue" : "Unlock Vault & Continue") {
                        model.startEngine()
                        model.setOnboardingStep(2)
                    }
                    .buttonStyle(.borderedProminent)
                } else {
                    Button("Start Using Draftback") {
                        model.completeOnboarding()
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 10)
            .padding(.bottom, 16)
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                Picker("", selection: Binding(
                    get: { model.onboardingStep },
                    set: { model.setOnboardingStep($0) }
                )) {
                    Text("1. Welcome").tag(0)
                    Text("2. Vault").tag(1)
                    Text("3. Permissions").tag(2)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
            }
        }
    }

    private var onboardingWelcomeStep: some View {
        VStack(spacing: 14) {
            Spacer(minLength: 4)

            if let url = resolveProjectAsset("128x128@2x.png"), let img = NSImage(contentsOf: url) {
                Image(nsImage: img)
                    .resizable()
                    .frame(width: 56, height: 56)
            }

            VStack(spacing: 5) {
                Text("Welcome to Draftback")
                    .font(.system(size: 20, weight: .semibold))
                Text("Never lose unsaved text again — private & local on your Mac.")
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }

            VStack(spacing: 0) {
                onboardingInfoRow(
                    symbol: "lock.shield.fill",
                    color: .blue,
                    title: "Encrypted Local Vault",
                    detail: "Drafts are encrypted with SQLCipher AES-256 and never leave your Mac."
                )
                Divider()
                onboardingInfoRow(
                    symbol: "eye.slash.fill",
                    color: .orange,
                    title: "Privacy-First Exclusions",
                    detail: "Password fields and managers (1Password, Bitwarden, Keychain) are always skipped."
                )
                Divider()
                onboardingInfoRow(
                    symbol: "lock.shield.fill",
                    color: .green,
                    title: "Private by Design",
                    detail: "No accounts, no cloud sync, and no draft data ever leaves your Mac."
                )
            }
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 10))
            .frame(maxWidth: 520)

            Spacer(minLength: 4)
        }
    }

    private var onboardingVaultStep: some View {
        VStack(spacing: 18) {
            Spacer(minLength: 8)

            Image(systemName: "key.fill")
                .font(.system(size: 40))
                .foregroundStyle(.blue)

            VStack(spacing: 6) {
                Text("Unlock Your Encrypted Vault")
                    .font(.system(size: 20, weight: .semibold))
                Text("Draftback stores its database encryption key safely in your macOS Keychain.")
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }

            VStack(alignment: .leading, spacing: 8) {
                Text("When you click Unlock Vault & Continue, macOS may ask for your login password once to grant Keychain access.")
                    .font(.system(size: 12.5))
                Text("Tip: Choose \"Always Allow\" so macOS does not ask again on future launches.")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
            }
            .padding(14)
            .frame(maxWidth: 480, alignment: .leading)
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 10))

            if model.engineStarted && model.status.store_ready {
                Label("Encrypted vault is unlocked and ready.", systemImage: "checkmark.circle.fill")
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(.green)
            }

            Spacer(minLength: 8)
        }
    }

    private var onboardingPermissionsStep: some View {
        VStack(spacing: 16) {
            Spacer(minLength: 4)

            Image(systemName: "checkmark.shield.fill")
                .font(.system(size: 36))
                .foregroundStyle(.blue)

            VStack(spacing: 5) {
                Text("Grant macOS Permissions")
                    .font(.system(size: 20, weight: .semibold))
                Text("Enable these local permissions so Draftback can capture drafts across apps.")
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }

            VStack(spacing: 0) {
                HStack(spacing: 12) {
                    Image(systemName: "accessibility")
                        .font(.system(size: 18))
                        .foregroundStyle(.blue)
                        .frame(width: 26)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Accessibility")
                            .font(.system(size: 13, weight: .medium))
                        Text("Reads text fields in native apps, browsers, and dialogs.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if model.status.accessibility {
                        Label("Granted", systemImage: "checkmark.circle.fill")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(.green)
                    } else {
                        Button("Grant") {
                            model.requestAccessibility()
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)

                Divider()

                HStack(spacing: 12) {
                    Image(systemName: "keyboard")
                        .font(.system(size: 18))
                        .foregroundStyle(.orange)
                        .frame(width: 26)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Input Monitoring")
                            .font(.system(size: 13, weight: .medium))
                        Text("Fallback capture for editors & terminals (requires Relaunch after enabling).")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    if model.status.input_monitoring {
                        Label("Granted", systemImage: "checkmark.circle.fill")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(.green)
                    } else {
                        HStack(spacing: 6) {
                            Button("Grant") {
                                model.requestInputMonitoring()
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)

                            Button("Relaunch") {
                                model.relaunchApp()
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)

                Divider()

                HStack(spacing: 12) {
                    Image(systemName: "power.circle")
                        .font(.system(size: 18))
                        .foregroundStyle(.secondary)
                        .frame(width: 26)
                    Text("Open at login")
                        .font(.system(size: 13, weight: .medium))
                    Spacer()
                    Toggle("", isOn: $model.settings.open_at_login)
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .onChange(of: model.settings.open_at_login) { _, _ in
                            model.saveSettings()
                        }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)

                Divider()

                HStack(spacing: 12) {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .font(.system(size: 18))
                        .foregroundStyle(.blue)
                        .frame(width: 26)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Auto-update in background")
                            .font(.system(size: 13, weight: .medium))
                        Text("Install & restart automatically when a newer version is available.")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    Toggle("", isOn: $model.settings.auto_update)
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .onChange(of: model.settings.auto_update) { _, _ in
                            model.saveSettings()
                        }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 11)
            }
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 10))
            .frame(maxWidth: 520)

            Spacer(minLength: 4)
        }
    }

    private func onboardingInfoRow(symbol: String, color: Color, title: String, detail: String) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 18))
                .foregroundStyle(color)
                .frame(width: 26)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                Text(detail)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private var permissionBanner: some View {
        HStack {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            Text("Accessibility permission is required to capture drafts.")
                .font(.system(size: 12))
            Spacer()
            Button("Reset") {
                model.resetAccessibilityPermission()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Button("Grant Permission") {
                model.requestAccessibility()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(Color.orange.opacity(0.12))
    }

    private var inputMonitoringBanner: some View {
        HStack {
            Image(systemName: "keyboard")
                .foregroundStyle(.orange)
            Text("Input Monitoring needs a relaunch after enabling in System Settings.")
                .font(.system(size: 12))
            Spacer()
            Button("Reset") {
                model.resetInputMonitoringPermission()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Button("Open Settings") {
                model.requestInputMonitoring()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Button("Relaunch") {
                model.relaunchApp()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(Color.orange.opacity(0.12))
    }

    private var draftsView: some View {
        VStack(spacing: 0) {
            GlassEffectContainer(spacing: 8) {
                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .foregroundStyle(.secondary)
                            .font(.system(size: 12))
                        TextField("Search saved drafts...", text: $model.searchQuery)
                            .textFieldStyle(.plain)
                            .font(.system(size: 13))
                            .focused($searchFocused)
                            .onChange(of: model.searchQuery) { _, _ in
                                model.refreshDrafts()
                            }
                            .onKeyPress(.downArrow) {
                                model.moveSelection(delta: 1)
                                return .handled
                            }
                            .onKeyPress(.upArrow) {
                                model.moveSelection(delta: -1)
                                return .handled
                            }
                            .onSubmit {
                                if model.copySelectedAndNotify() {
                                    onClose()
                                }
                            }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .glassEffect(.regular.interactive(), in: Capsule())

                    if model.settings.show_advanced {
                        GlassDecodeModePicker(selection: $model.decodeMode) {
                            model.refreshDrafts()
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)

            Divider()

            HSplitView {
                ScrollViewReader { proxy in
                    List(selection: $model.selectedDraftID) {
                        if model.drafts.isEmpty {
                            Text("No drafts captured yet")
                                .foregroundStyle(.secondary)
                                .font(.system(size: 12))
                                .frame(maxWidth: .infinity, alignment: .center)
                                .padding(.vertical, 24)
                        } else {
                            ForEach(groupedDrafts, id: \.title) { group in
                                Section(group.title) {
                                    ForEach(group.items) { item in
                                        draftRow(item)
                                            .tag(item.id)
                                            .id(item.id)
                                    }
                                }
                            }
                        }
                    }
                    .listStyle(.inset)
                    .onChange(of: model.selectedDraftID) { _, newID in
                        if let newID {
                            proxy.scrollTo(newID, anchor: .center)
                        }
                    }
                }
                .frame(minWidth: 235, idealWidth: 265, maxWidth: 320)

                previewPane
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func draftRow(_ item: DraftItem) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                if let icon = model.appIcon(bundleId: item.bundle_id) {
                    Image(nsImage: icon)
                        .resizable()
                        .frame(width: 15, height: 15)
                        .cornerRadius(3)
                } else {
                    Text(String(item.app_name.prefix(1)).uppercased())
                        .font(.system(size: 10, weight: .bold))
                        .frame(width: 15, height: 15)
                        .background(.quaternary, in: RoundedRectangle(cornerRadius: 3))
                }

                Text(item.app_name)
                    .font(.system(size: 12, weight: .semibold))
                    .lineLimit(1)

                Spacer(minLength: 4)

                Text(
                    model.settings.show_advanced
                        ? "\(item.source) · \(formatTime(item.updated_at_ms))"
                        : formatTime(item.updated_at_ms)
                )
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
            }

            Text(
                item.text
                    .replacingOccurrences(of: "\n", with: " ")
                    .trimmingCharacters(in: .whitespaces)
            )
            .font(.system(size: 12))
            .foregroundStyle(.secondary)
            .lineLimit(1)
        }
        .padding(.vertical, 2)
    }

    private var previewPane: some View {
        let selected = model.drafts.first(where: { $0.id == model.selectedDraftID })

        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 7) {
                if let selected {
                    if let icon = model.appIcon(bundleId: selected.bundle_id) {
                        Image(nsImage: icon)
                            .resizable()
                            .frame(width: 16, height: 16)
                            .cornerRadius(3)
                    }
                    Text(previewMetaText(selected))
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(previewMetaText(selected))
                } else {
                    Text("Select a draft")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
                Spacer()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)

            Divider()

            ScrollView {
                Text(selected?.text ?? "")
                    .font(
                        model.settings.show_advanced && model.decodeMode == .raw
                            ? .system(size: 12.5, design: .monospaced)
                            : .system(size: 13.5)
                    )
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
            }

            Divider()

            HStack {
                Text("↑↓ navigate · ↵ copy & close · ⎋ close")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    if model.copySelectedAndNotify() {
                        onClose()
                    }
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                }
                .buttonStyle(.borderedProminent)
                .disabled(selected == nil)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
        }
    }

    private var updateBanner: some View {
        HStack(spacing: 10) {
            if model.updateInstalling {
                ProgressView()
                    .controlSize(.small)
            } else {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 20))
                    .foregroundStyle(.white, .blue)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(model.updateInstalling ? "Updating to v\(model.latestVersion)…" : "Update available: v\(model.latestVersion)")
                    .font(.system(size: 12.5, weight: .semibold))
                if model.updateInstalling {
                    ProgressView(value: min(max(model.updateProgress, 0), 1))
                        .progressViewStyle(.linear)
                        .frame(maxWidth: 360)
                    Text("\(model.updateStage.isEmpty ? "Installing…" : model.updateStage) \(Int((min(max(model.updateProgress, 0), 1)) * 100))%")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                } else if !model.updateInstallError.isEmpty {
                    Text("Update failed: \(model.updateInstallError)")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.red)
                } else {
                    Text("You're on v\(model.currentVersion). Updates automatically via Homebrew or direct DMG install.")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            if !model.updateInstalling {
                Button("Update Now") {
                    model.installUpdate()
                }
                .buttonStyle(.borderedProminent)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.blue.opacity(0.08))
    }

    private func settingLabel(_ title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
            Text(subtitle)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }
    }

    private var settingsView: some View {
        VStack(spacing: 0) {
            if model.updateAvailable {
                updateBanner
                Divider()
            }

            Form {
                Section("Storage & Retention") {
                    TextField("Retention TTL (hours)", value: $model.settings.ttl_hours, format: .number)
                        .multilineTextAlignment(.trailing)
                        .onChange(of: model.settings.ttl_hours) { _, _ in
                            scheduleNumberSave()
                        }

                    TextField("Disk Limit (MB)", value: $model.settings.max_disk_mb, format: .number)
                        .multilineTextAlignment(.trailing)
                        .onChange(of: model.settings.max_disk_mb) { _, _ in
                            scheduleNumberSave()
                        }

                    TextField("Data Cache Limit (MB)", value: $model.settings.max_ram_cache_mb, format: .number)
                        .multilineTextAlignment(.trailing)
                        .onChange(of: model.settings.max_ram_cache_mb) { _, _ in
                            scheduleNumberSave()
                        }

                    HStack(alignment: .center, spacing: 12) {
                        settingLabel(
                            "Vault Usage",
                            subtitle: "Drafts: \(model.storageStats.draft_count) · Text: \(formatBytes(model.storageStats.total_text_bytes)) · DB: \(formatBytes(Int(model.storageStats.db_file_bytes)))"
                        )
                        Spacer(minLength: 8)
                        HStack(spacing: 8) {
                            Button("Prune Now") {
                                model.pruneNow()
                            }

                            if clearArmed {
                                Button("Cancel") {
                                    clearArmed = false
                                }
                                Button("Confirm Clear?", role: .destructive) {
                                    clearArmed = false
                                    model.clearAll()
                                }
                                .buttonStyle(.borderedProminent)
                                .tint(.red)
                            } else {
                                Button("Clear All", role: .destructive) {
                                    clearArmed = true
                                    Task { @MainActor in
                                        try? await Task.sleep(for: .seconds(4))
                                        clearArmed = false
                                    }
                                }
                            }
                        }
                    }
                }

                Section("General & Capture") {
                    Toggle(isOn: $model.settings.open_at_login) {
                        settingLabel(
                            "Open at login",
                            subtitle: "Start Draftback automatically when signing in to macOS"
                        )
                    }
                    .onChange(of: model.settings.open_at_login) { _, enabled in
                        model.saveSettings(
                            hint: enabled ? "Open at login enabled" : "Open at login disabled"
                        )
                    }

                    Toggle(isOn: $model.settings.show_dock_icon) {
                        settingLabel(
                            "Show Dock icon",
                            subtitle: "Keep Draftback visible in the Dock and Cmd+Tab switcher"
                        )
                    }
                    .onChange(of: model.settings.show_dock_icon) { _, _ in
                        model.saveSettings()
                    }

                    Toggle(isOn: $model.settings.show_advanced) {
                        settingLabel(
                            "Show advanced details",
                            subtitle: "Display Telex, VNI, Korean, and Japanese decoder tabs in Drafts"
                        )
                    }
                    .onChange(of: model.settings.show_advanced) { _, _ in
                        model.saveSettings()
                    }

                    Toggle(isOn: $model.settings.ignore_option_shortcuts) {
                        settingLabel(
                            "Ignore Option (⌥) shortcuts",
                            subtitle: "Skip Option-modified hotkeys in hardware keystroke fallback"
                        )
                    }
                    .onChange(of: model.settings.ignore_option_shortcuts) { _, _ in
                        model.saveSettings()
                    }
                }

                Section("Appearance & Decoder") {
                    Picker(selection: $model.settings.theme) {
                        ForEach(ThemePreference.allCases) { theme in
                            Text(theme.label).tag(theme)
                        }
                    } label: {
                        settingLabel(
                            "Theme",
                            subtitle: "Match macOS appearance or force Light / Dark"
                        )
                    }
                    .pickerStyle(.segmented)
                    .onChange(of: model.settings.theme) { _, _ in
                        model.saveSettings(hint: "Theme saved")
                    }

                    Picker(selection: $model.settings.fallback_decoder) {
                        ForEach(FallbackDecoderPreference.allCases) { pref in
                            Text(pref.label).tag(pref)
                        }
                    } label: {
                        settingLabel(
                            "Default Fallback Decoder",
                            subtitle: "Decoder used when Drafts is set to Auto"
                        )
                    }
                    .onChange(of: model.settings.fallback_decoder) { _, _ in
                        model.saveSettings(hint: "Fallback language saved")
                        model.refreshDrafts()
                    }
                }

                Section("Updates") {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Current version: v\(model.currentVersion)")
                            if model.updateInstalling {
                                Text("\(model.updateStage.isEmpty ? "Updating…" : model.updateStage) \(Int((min(max(model.updateProgress, 0), 1)) * 100))%")
                                    .foregroundStyle(.blue)
                                ProgressView(value: min(max(model.updateProgress, 0), 1))
                                    .progressViewStyle(.linear)
                                    .frame(maxWidth: 280)
                            } else if model.updateAvailable {
                                Text("New version available: v\(model.latestVersion)")
                                    .foregroundStyle(.blue)
                            } else if model.updateChecking {
                                Text("Checking for updates…")
                                    .foregroundStyle(.secondary)
                            } else if !model.updateError.isEmpty {
                                Text("Update check failed: \(model.updateError)")
                                    .foregroundStyle(.secondary)
                            } else if model.latestVersion.isEmpty {
                                Text("Not checked yet")
                                    .foregroundStyle(.secondary)
                            } else {
                                Text("You're up to date")
                                    .foregroundStyle(.secondary)
                            }
                            if !model.updateInstallError.isEmpty && !model.updateInstalling {
                                Text("Update failed: \(model.updateInstallError)")
                                    .foregroundStyle(.red)
                            }
                        }
                        .font(.system(size: 12))
                        Spacer()
                        if model.updateAvailable && !model.updateInstalling {
                            Button("Update to v\(model.latestVersion)") {
                                model.installUpdate()
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        if model.updateAvailable && !model.updateInstalling {
                            Button("Release Notes") {
                                model.openUpdate()
                            }
                        }
                        Button(model.updateChecking ? "Checking…" : "Check for Updates") {
                            model.checkForUpdate()
                        }
                        .disabled(model.updateChecking || model.updateInstalling)
                    }
                    Toggle(isOn: $model.settings.auto_update) {
                        settingLabel(
                            "Auto-update in background",
                            subtitle: "Checks GitHub Releases every 6h and installs silently via Homebrew or verified DMG"
                        )
                    }
                    .onChange(of: model.settings.auto_update) { _, enabled in
                        model.saveSettings(
                            hint: enabled ? "Auto-update enabled" : "Auto-update disabled"
                        )
                    }
                }

                Section {
                    HStack(alignment: .center, spacing: 12) {
                        settingLabel(
                            "Uninstall Draftback",
                            subtitle: "Remove Draftback.app, LaunchAgent, Keychain key, TCC permissions, and all local drafts"
                        )
                        Spacer(minLength: 8)
                        HStack(spacing: 8) {
                            if uninstallArmed {
                                Button("Cancel") {
                                    uninstallArmed = false
                                    model.settingsHint = ""
                                }
                                Button("Confirm Uninstall?", role: .destructive) {
                                    uninstallArmed = false
                                    model.uninstallCompletely()
                                }
                                .buttonStyle(.borderedProminent)
                                .tint(.red)
                            } else {
                                Button("Uninstall", role: .destructive) {
                                    uninstallArmed = true
                                    model.settingsHint = "Click Confirm Uninstall? to delete app & all data"
                                    Task { @MainActor in
                                        try? await Task.sleep(for: .seconds(5))
                                        uninstallArmed = false
                                    }
                                }
                                .buttonStyle(.borderedProminent)
                                .tint(.red)
                            }
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(Color.red.opacity(0.06))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.red.opacity(0.55), lineWidth: 1)
                    )
                    .listRowInsets(EdgeInsets())
                } header: {
                    Text("Danger Zone")
                        .foregroundStyle(.red)
                }
            }
            .formStyle(.grouped)

            if !model.settingsHint.isEmpty {
                Divider()
                HStack {
                    Text(model.settingsHint)
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                    Spacer()
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
            }
        }
    }

    private var aboutView: some View {
        VStack(spacing: 14) {
            Spacer(minLength: 4)

            if let url = resolveProjectAsset("128x128@2x.png"), let img = NSImage(contentsOf: url) {
                Image(nsImage: img)
                    .resizable()
                    .frame(width: 64, height: 64)
            }

            HStack(spacing: 8) {
                Text("draftback")
                    .font(.system(size: 18, weight: .semibold))
                Text("v\(model.currentVersion)")
                    .font(.system(size: 11, weight: .medium))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .background(.quaternary, in: Capsule())
            }

            Text("Private, encrypted draft recovery for macOS.")
                .font(.system(size: 12.5))
                .foregroundStyle(.secondary)

            VStack(spacing: 0) {
                aboutRow("Developer", "sonnh (@sonnguyen2000-github)")
                Divider()
                aboutRow("Copyright", "© 2026 · MIT License")
                Divider()
                aboutRow("Security", "SQLCipher AES-256 · OS Keychain · Drafts stay on device")
            }
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))
            .overlay(
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(.separator, lineWidth: 0.5)
            )
            .padding(.horizontal, 28)

            HStack(spacing: 10) {
                Button {
                    showSupport = true
                } label: {
                    Label("Support Draftback", systemImage: "cup.and.saucer.fill")
                }
                .buttonStyle(.borderedProminent)
                .tint(.orange)

                Button("GitHub Repo") {
                    if let url = URL(string: "https://github.com/sonnguyen2000-github/draftback") {
                        NSWorkspace.shared.open(url)
                    }
                }
                Button("Copy Diagnostics") {
                    model.copyDiagnostics()
                }
                Button("Report a Bug") {
                    let body = """
                    ### Environment
                    - draftback: v\(model.currentVersion) (macOS)
                    - OS: macOS \(ProcessInfo.processInfo.operatingSystemVersionString)
                    """
                    let encodedTitle = "[Bug]: ".addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? ""
                    let encodedBody = body.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? ""
                    if let url = URL(string: "https://github.com/sonnguyen2000-github/draftback/issues/new?title=\(encodedTitle)&body=\(encodedBody)") {
                        NSWorkspace.shared.open(url)
                    }
                }
            }

            Spacer(minLength: 4)
        }
        .padding(.horizontal, 16)
        .sheet(isPresented: $showSupport) {
            SupportView(onClose: { showSupport = false })
        }
    }

    private func aboutRow(_ key: String, _ val: String) -> some View {
        HStack {
            Text(key)
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
            Spacer()
            Text(val)
                .font(.system(size: 12, weight: .medium))
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
    }

    private var statusbar: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(model.status.paused ? Color.yellow : Color.green)
                .frame(width: 7, height: 7)

            Text(statusSummaryText)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)

            Spacer()

            Text(model.status.shortcut)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 16)
        .padding(.top, 5)
        .padding(.bottom, 13)
    }

    private var statusSummaryText: String {
        let base = model.status.paused ? "Paused" : "Watching"
        guard model.settings.show_advanced else { return base }
        let ax = model.status.accessibility ? "ok" : "denied"
        let hid = model.status.input_monitoring ? "ok" : "denied"
        let db = model.status.store_ready ? "ready" : "unavailable"
        return "\(base) · AX: \(ax) · HID: \(hid) · Encrypted DB: \(db)"
    }

    private func scheduleNumberSave() {
        numberSaveTask?.cancel()
        numberSaveTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            model.saveSettings()
        }
    }

    private func previewMetaText(_ item: DraftItem) -> String {
        if model.settings.show_advanced {
            let win = item.window_title.map { " · \($0)" } ?? ""
            let inputSrc: String = {
                guard item.source == "fallback", let raw = item.input_source_id else { return "" }
                let short = raw.split(separator: ".").last.map(String.init) ?? raw
                return " · \(short)"
            }()
            return "\(item.app_name)\(win) (\(item.source)\(inputSrc)) · \(formatTime(item.updated_at_ms))"
        }
        return "\(item.app_name) · \(formatTime(item.updated_at_ms))"
    }

    private var groupedDrafts: [(title: String, items: [DraftItem])] {
        let cal = Calendar.current
        var buckets: [(title: String, items: [DraftItem])] = []
        for item in model.drafts {
            let date = Date(timeIntervalSince1970: TimeInterval(item.updated_at_ms) / 1000.0)
            let label: String
            if cal.isDateInToday(date) {
                label = "Today"
            } else if cal.isDateInYesterday(date) {
                label = "Yesterday"
            } else {
                label = date.formatted(date: .abbreviated, time: .omitted)
            }
            if let lastIdx = buckets.indices.last, buckets[lastIdx].title == label {
                buckets[lastIdx].items.append(item)
            } else {
                buckets.append((title: label, items: [item]))
            }
        }
        return buckets
    }

    private func formatTime(_ ms: UInt64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0)
        return date.formatted(date: .omitted, time: .standard)
    }

    private func formatBytes(_ bytes: Int) -> String {
        if bytes < 1024 { return "\(bytes) B" }
        if bytes < 1024 * 1024 { return String(format: "%.1f KB", Double(bytes) / 1024.0) }
        return String(format: "%.2f MB", Double(bytes) / (1024.0 * 1024.0))
    }
}

private struct GlassDecodeModePicker: View {
    @Binding var selection: DecodeMode
    let onChange: () -> Void

    @Namespace private var selectionNamespace

    var body: some View {
        HStack(spacing: 2) {
            ForEach(DecodeMode.allCases) { mode in
                let isSelected = mode == selection
                Button {
                    guard selection != mode else { return }
                    selection = mode
                    onChange()
                } label: {
                    Text(mode.label)
                        .font(.system(size: 12.5, weight: isSelected ? .semibold : .medium))
                        .foregroundStyle(isSelected ? Color.primary : Color.primary.opacity(0.72))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 5)
                        .frame(minWidth: 54)
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .background {
                    if isSelected {
                        Capsule()
                            .fill(Color.primary.opacity(0.14))
                            .overlay(
                                Capsule()
                                    .strokeBorder(Color.white.opacity(0.08), lineWidth: 0.5)
                            )
                            .shadow(color: .black.opacity(0.12), radius: 1, y: 1)
                            .matchedGeometryEffect(id: "decodeModeSelection", in: selectionNamespace)
                    }
                }
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(3)
        .glassEffect(.regular.interactive(), in: Capsule())
        .animation(.snappy(duration: 0.18), value: selection)
    }
}
