const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let currentMode = "telex";
let currentTheme = "system";
let activeTab = "drafts";
let showAdvanced = false;
let drafts = [];
let selectedIndex = 0;
let searchTimer = null;
let settingsHintTimer = null;
let toastTimer = null;
let clearArmed = false;
let clearArmTimer = null;
const iconCache = new Map();
const iconPending = new Set();

const tabDraftsBtn = document.getElementById("tabDraftsBtn");
const tabSettingsBtn = document.getElementById("tabSettingsBtn");
const tabAboutBtn = document.getElementById("tabAboutBtn");
const searchWrap = document.getElementById("searchWrap");
const searchInput = document.getElementById("searchInput");
const modeGroup = document.getElementById("modeGroup");
const draftsView = document.getElementById("draftsView");
const settingsView = document.getElementById("settingsView");
const aboutView = document.getElementById("aboutView");

const draftList = document.getElementById("draftList");
const previewMeta = document.getElementById("previewMeta");
const previewText = document.getElementById("previewText");
const copyBtn = document.getElementById("copyBtn");
const pauseBtn = document.getElementById("pauseBtn");
const pauseIconPath = document.getElementById("pauseIconPath");
const pauseLabel = document.getElementById("pauseLabel");

const PAUSE_ICON_PATH =
  "M4 6.5V17.5C4 18.8807 5.11929 20 6.5 20H7.5C8.88071 20 10 18.8807 10 17.5V6.5C10 5.11929 8.88071 4 7.5 4H6.5C5.11929 4 4 5.11929 4 6.5ZM14 6.5V17.5C14 18.8807 15.1193 20 16.5 20H17.5C18.8807 20 20 18.8807 20 17.5V6.5C20 5.11929 18.8807 4 17.5 4H16.5C15.1193 4 14 5.11929 14 6.5Z";
const PLAY_ICON_PATH =
  "M5.5 6.5147V17.4858C5.5 19.8633 8.13367 21.2961 10.1298 20.0045L18.6074 14.519C20.4344 13.3368 20.4344 10.6637 18.6074 9.48155L10.1298 3.99599C8.13367 2.7044 5.5 4.13719 5.5 6.5147Z";
const permissionBanner = document.getElementById("permissionBanner");
const grantBtn = document.getElementById("grantBtn");
const statusDot = document.getElementById("statusDot");
const statusText = document.getElementById("statusText");
const shortcutText = document.getElementById("shortcutText");
const toast = document.getElementById("toast");

const showAdvancedInput = document.getElementById("showAdvancedInput");
const showDockIconInput = document.getElementById("showDockIconInput");
const ignoreOptionInput = document.getElementById("ignoreOptionInput");
const ttlHoursInput = document.getElementById("ttlHoursInput");
const maxDiskMbInput = document.getElementById("maxDiskMbInput");
const maxRamMbInput = document.getElementById("maxRamMbInput");
const usageStatsText = document.getElementById("usageStatsText");
const pruneBtn = document.getElementById("pruneBtn");
const clearAllBtn = document.getElementById("clearAllBtn");
const quitBtn = document.getElementById("quitBtn");
const settingsSavedHint = document.getElementById("settingsSavedHint");

const aboutVersion = document.getElementById("aboutVersion");
const aboutDeveloper = document.getElementById("aboutDeveloper");
const aboutCopyright = document.getElementById("aboutCopyright");
const aboutPlatform = document.getElementById("aboutPlatform");
const repoBtn = document.getElementById("repoBtn");
const copyDiagBtn = document.getElementById("copyDiagBtn");
const reportBugBtn = document.getElementById("reportBugBtn");

let cachedAboutInfo = null;
let cachedStatus = null;

function formatTime(ms) {
  if (!ms) return "";
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

function formatDateGroup(ms) {
  if (!ms) return "Earlier";
  const d = new Date(ms);
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfDay = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diffDays = Math.round((startOfToday - startOfDay) / 86_400_000);
  if (diffDays === 0) return "Today";
  if (diffDays === 1) return "Yesterday";
  return d.toLocaleDateString([], { month: "short", day: "numeric" });
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function applyTheme(theme) {
  currentTheme = theme === "dark" || theme === "light" ? theme : "system";
  if (currentTheme === "system") {
    delete document.documentElement.dataset.theme;
  } else {
    document.documentElement.dataset.theme = currentTheme;
  }
  document.querySelectorAll(".theme-btn").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.theme === currentTheme);
  });
}

function showToast(msg) {
  clearTimeout(toastTimer);
  toast.textContent = msg;
  toast.classList.remove("hidden");
  toastTimer = setTimeout(() => {
    toast.classList.add("hidden");
  }, 1200);
}

function showSettingsHint(msg) {
  clearTimeout(settingsHintTimer);
  settingsSavedHint.textContent = msg;
  settingsHintTimer = setTimeout(() => {
    settingsSavedHint.textContent = "";
  }, 3000);
}

function resetClearArm() {
  clearArmed = false;
  clearTimeout(clearArmTimer);
  clearAllBtn.textContent = "Clear All";
}

function setActiveTab(tab) {
  activeTab = tab;
  const isDrafts = tab === "drafts";
  const isSettings = tab === "settings";
  const isAbout = tab === "about";

  tabDraftsBtn.classList.toggle("active", isDrafts);
  tabDraftsBtn.setAttribute("aria-selected", String(isDrafts));
  tabSettingsBtn.classList.toggle("active", isSettings);
  tabSettingsBtn.setAttribute("aria-selected", String(isSettings));
  tabAboutBtn.classList.toggle("active", isAbout);
  tabAboutBtn.setAttribute("aria-selected", String(isAbout));

  draftsView.classList.toggle("hidden", !isDrafts);
  settingsView.classList.toggle("hidden", !isSettings);
  aboutView.classList.toggle("hidden", !isAbout);
  searchWrap.classList.toggle("hidden", !isDrafts);
  modeGroup.classList.toggle("hidden", !isDrafts || !showAdvanced);

  if (isDrafts) {
    searchInput.focus();
  } else if (isSettings) {
    refreshStorageStats();
  } else if (isAbout) {
    refreshAboutInfo();
  }
}

async function ensureAppIcon(bundleId) {
  if (!bundleId || iconCache.has(bundleId) || iconPending.has(bundleId)) {
    return;
  }
  iconPending.add(bundleId);
  try {
    const dataUrl = await invoke("get_app_icon", { bundleId });
    iconCache.set(bundleId, dataUrl || null);
    if (dataUrl) {
      renderList();
      renderPreview();
    }
  } catch (_) {
    iconCache.set(bundleId, null);
  } finally {
    iconPending.delete(bundleId);
  }
}

function createIconEl(item) {
  const bundleId = item.bundle_id;
  if (bundleId) {
    const cached = iconCache.get(bundleId);
    if (cached) {
      const img = document.createElement("img");
      img.className = "app-icon";
      img.src = cached;
      img.alt = "";
      return img;
    }
    if (!iconCache.has(bundleId)) {
      ensureAppIcon(bundleId);
    }
  }
  const fallback = document.createElement("span");
  fallback.className = "app-icon-fallback";
  fallback.textContent = (item.app_name || "?").charAt(0).toUpperCase();
  return fallback;
}

async function refreshStatus() {
  try {
    const status = await invoke("get_status");
    cachedStatus = status;
    permissionBanner.classList.toggle("hidden", status.accessibility);
    pauseLabel.textContent = status.paused ? "Resume" : "Pause";
    pauseIconPath.setAttribute("d", status.paused ? PLAY_ICON_PATH : PAUSE_ICON_PATH);
    shortcutText.textContent = status.shortcut;
    statusDot.classList.toggle("paused", status.paused);

    if (showAdvanced) {
      const parts = [
        status.paused ? "Paused" : "Watching",
        `AX: ${status.accessibility ? "ok" : "denied"}`,
        `HID: ${status.input_monitoring ? "ok" : "denied"}`,
        status.store_ready ? "Encrypted DB: ready" : `DB error: ${status.store_error || "unavailable"}`,
      ];
      statusText.textContent = parts.join(" · ");
    } else {
      statusText.textContent = status.paused ? "Paused" : "Watching";
    }
  } catch (err) {
    statusText.textContent = `Status error: ${err}`;
  }
}

async function refreshDrafts() {
  try {
    drafts = await invoke("search_drafts", {
      query: searchInput.value,
      mode: showAdvanced ? currentMode : "telex",
      limit: 60,
    });
    if (selectedIndex >= drafts.length) {
      selectedIndex = Math.max(0, drafts.length - 1);
    }
    renderList();
    renderPreview();
  } catch (err) {
    previewMeta.textContent = `Error: ${err}`;
  }
}

function renderList() {
  draftList.innerHTML = "";
  if (drafts.length === 0) {
    const empty = document.createElement("li");
    empty.className = "empty-state";
    empty.textContent = searchInput.value.trim()
      ? "No matching drafts found"
      : "No drafts saved yet — start typing in any app";
    draftList.appendChild(empty);
    return;
  }

  let lastGroup = null;
  let selectedEl = null;

  drafts.forEach((item, idx) => {
    const groupLabel = formatDateGroup(item.updated_at_ms);
    if (groupLabel !== lastGroup) {
      const header = document.createElement("li");
      header.className = "date-group-label";
      header.textContent = groupLabel;
      draftList.appendChild(header);
      lastGroup = groupLabel;
    }

    const li = document.createElement("li");
    li.className = `draft-item${idx === selectedIndex ? " selected" : ""}`;
    if (idx === selectedIndex) {
      selectedEl = li;
    }

    const head = document.createElement("div");
    head.className = "draft-item-head";
    const appWrap = document.createElement("div");
    appWrap.className = "draft-item-app";
    const appSpan = document.createElement("span");
    appSpan.className = "draft-item-app-name";
    appSpan.textContent = item.app_name;
    appWrap.append(createIconEl(item), appSpan);

    const badge = document.createElement("span");
    badge.className = "draft-item-badge";
    badge.textContent = showAdvanced
      ? `${item.source} · ${formatTime(item.updated_at_ms)}`
      : formatTime(item.updated_at_ms);
    head.append(appWrap, badge);

    const snippet = document.createElement("div");
    snippet.className = "draft-item-snippet";
    snippet.textContent = item.text.replace(/\s+/g, " ");

    li.append(head, snippet);
    li.addEventListener("click", () => {
      selectedIndex = idx;
      renderList();
      renderPreview();
    });
    li.addEventListener("dblclick", () => copySelectedAndHide());
    draftList.appendChild(li);
  });

  if (selectedEl) {
    selectedEl.scrollIntoView({ block: "nearest" });
  }
}

function renderPreview() {
  const item = drafts[selectedIndex];
  if (!item) {
    previewMeta.textContent = "Select a draft";
    previewText.textContent = "";
    previewText.classList.remove("mono");
    copyBtn.disabled = true;
    return;
  }

  previewMeta.innerHTML = "";
  const label = document.createElement("span");
  if (showAdvanced) {
    const win = item.window_title ? ` · ${item.window_title}` : "";
    label.textContent = `${item.app_name}${win} (${item.source}) · ${formatTime(item.updated_at_ms)}`;
  } else {
    label.textContent = `${item.app_name} · ${formatTime(item.updated_at_ms)}`;
  }
  label.title = label.textContent;
  previewMeta.append(createIconEl(item), label);
  previewText.textContent = item.text;
  previewText.classList.toggle("mono", showAdvanced && currentMode === "raw");
  copyBtn.disabled = false;
}

async function copySelectedAndHide() {
  const item = drafts[selectedIndex];
  if (!item) return;
  await invoke("copy_to_clipboard", { text: item.text });
  showToast("Copied to clipboard");
  setTimeout(() => {
    invoke("hide_window");
  }, 140);
}

function applyDisplaySetting(advanced) {
  showAdvanced = Boolean(advanced);
  modeGroup.classList.toggle("hidden", activeTab !== "drafts" || !showAdvanced);
  refreshStatus();
  renderList();
  renderPreview();
}

function applyStatsDto(stats) {
  ttlHoursInput.value = stats.settings.ttl_hours;
  maxDiskMbInput.value = stats.settings.max_disk_mb;
  maxRamMbInput.value = stats.settings.max_ram_cache_mb;
  ignoreOptionInput.checked = stats.settings.ignore_option_shortcuts !== false;
  showAdvancedInput.checked = Boolean(stats.settings.show_advanced);
  showDockIconInput.checked = Boolean(stats.settings.show_dock_icon);
  applyTheme(stats.settings.theme || "system");
  applyDisplaySetting(stats.settings.show_advanced);

  usageStatsText.textContent =
    `Drafts: ${stats.draft_count} · Text: ${formatBytes(stats.total_text_bytes)} · ` +
    `DB: ${formatBytes(stats.db_file_bytes)} · Icon cache: ${stats.icon_cache_entries} (${formatBytes(stats.icon_cache_bytes)})`;
}

async function refreshStorageStats() {
  try {
    const stats = await invoke("get_storage_stats");
    applyStatsDto(stats);
  } catch (err) {
    usageStatsText.textContent = `Stats error: ${err}`;
  }
}

async function refreshAboutInfo() {
  try {
    const info = await invoke("get_about_info");
    cachedAboutInfo = info;
    aboutVersion.textContent = `v${info.version}`;
    aboutDeveloper.textContent = info.developer;
    aboutCopyright.textContent = `© ${info.year} · ${info.license} License`;
    aboutPlatform.textContent = info.os_info;
  } catch (_) {}
}

function buildDiagnosticsText() {
  const info = cachedAboutInfo || { version: "0.1.0", os_info: "macos" };
  const st = cachedStatus || {};
  return [
    `App: draftback v${info.version}`,
    `Platform: ${info.os_info}`,
    `Accessibility: ${st.accessibility ? "granted" : "denied"}`,
    `Input Monitoring: ${st.input_monitoring ? "granted" : "denied"}`,
    `Encrypted Store: ${st.store_ready ? "ready" : st.store_error || "unavailable"}`,
    `Theme: ${currentTheme}`,
  ].join("\n");
}

tabDraftsBtn.addEventListener("click", () => setActiveTab("drafts"));
tabSettingsBtn.addEventListener("click", () => setActiveTab("settings"));
tabAboutBtn.addEventListener("click", () => setActiveTab("about"));

repoBtn.addEventListener("click", async () => {
  const info = cachedAboutInfo || (await invoke("get_about_info"));
  await invoke("open_external_url", { url: info.repo_url });
});

copyDiagBtn.addEventListener("click", async () => {
  if (!cachedAboutInfo) {
    await refreshAboutInfo();
  }
  await invoke("copy_to_clipboard", { text: buildDiagnosticsText() });
  showToast("Diagnostics copied");
});

reportBugBtn.addEventListener("click", async () => {
  if (!cachedAboutInfo) {
    await refreshAboutInfo();
  }
  const info = cachedAboutInfo;
  const body = [
    "### Describe the bug",
    "",
    "### Steps to reproduce",
    "1. ",
    "",
    "### Environment",
    "```",
    buildDiagnosticsText(),
    "```",
  ].join("\n");
  const url = `${info.repo_url}/issues/new?title=${encodeURIComponent("[Bug]: ")}&body=${encodeURIComponent(body)}`;
  await invoke("open_external_url", { url });
});

document.querySelectorAll(".mode-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    currentMode = btn.dataset.mode;
    document.querySelectorAll(".mode-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    refreshDrafts();
  });
});

document.querySelectorAll(".theme-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    applyTheme(btn.dataset.theme);
    persistSettings("Theme saved");
  });
});

searchInput.addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(refreshDrafts, 100);
});

pauseBtn.addEventListener("click", async () => {
  await invoke("toggle_pause");
  await refreshStatus();
});

grantBtn.addEventListener("click", async () => {
  await invoke("request_accessibility_permission");
  await refreshStatus();
});

copyBtn.addEventListener("click", copySelectedAndHide);

let settingsSaveTimer = null;

async function persistSettings(hintText = "Saved") {
  clearTimeout(settingsSaveTimer);
  try {
    const payload = {
      ttl_hours: Number(ttlHoursInput.value) || 48,
      max_disk_mb: Number(maxDiskMbInput.value) || 50,
      max_ram_cache_mb: Number(maxRamMbInput.value) || 16,
      ignore_option_shortcuts: ignoreOptionInput.checked,
      show_advanced: showAdvancedInput.checked,
      show_dock_icon: showDockIconInput.checked,
      theme: currentTheme,
    };
    const stats = await invoke("update_settings", { settings: payload });
    applyStatsDto(stats);
    await refreshDrafts();
    showSettingsHint(hintText);
  } catch (err) {
    showSettingsHint(`Save failed: ${err}`);
  }
}

for (const checkbox of [showAdvancedInput, showDockIconInput, ignoreOptionInput]) {
  checkbox.addEventListener("change", () => {
    persistSettings("Saved");
  });
}

for (const numInput of [ttlHoursInput, maxDiskMbInput, maxRamMbInput]) {
  numInput.addEventListener("input", () => {
    clearTimeout(settingsSaveTimer);
    settingsSaveTimer = setTimeout(() => {
      persistSettings("Saved");
    }, 400);
  });
  numInput.addEventListener("change", () => {
    persistSettings("Saved");
  });
}

pruneBtn.addEventListener("click", async () => {
  try {
    const stats = await invoke("prune_now");
    await refreshStorageStats();
    await refreshDrafts();
    const total = (stats.expired_deleted || 0) + (stats.cap_deleted || 0);
    showSettingsHint(
      total > 0
        ? `Pruned ${stats.expired_deleted} expired, ${stats.cap_deleted} over quota`
        : "Nothing to prune"
    );
  } catch (err) {
    showSettingsHint(`Prune failed: ${err}`);
  }
});

clearAllBtn.addEventListener("click", async () => {
  if (!clearArmed) {
    clearArmed = true;
    clearAllBtn.textContent = "Confirm Clear All?";
    clearTimeout(clearArmTimer);
    clearArmTimer = setTimeout(resetClearArm, 4000);
    return;
  }
  resetClearArm();
  try {
    const deleted = await invoke("clear_all_drafts");
    iconCache.clear();
    await refreshStorageStats();
    await refreshDrafts();
    showSettingsHint(`Cleared ${deleted} drafts`);
  } catch (err) {
    showSettingsHint(`Clear failed: ${err}`);
  }
});

quitBtn.addEventListener("click", () => {
  invoke("quit_app");
});

window.addEventListener("keydown", async (e) => {
  if (e.key === "Escape") {
    e.preventDefault();
    await invoke("hide_window");
    return;
  }
  if (activeTab !== "drafts") return;

  if (e.key === "ArrowDown") {
    e.preventDefault();
    if (selectedIndex < drafts.length - 1) {
      selectedIndex += 1;
      renderList();
      renderPreview();
    }
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (selectedIndex > 0) {
      selectedIndex -= 1;
      renderList();
      renderPreview();
    }
  } else if (e.key === "Enter" && drafts[selectedIndex]) {
    e.preventDefault();
    await copySelectedAndHide();
  }
});

window.addEventListener("focus", () => {
  if (activeTab === "drafts") {
    searchInput.focus();
  }
  refreshStatus();
  refreshDrafts();
});

listen("draftback://open-tab", (event) => {
  const tab = event.payload;
  if (tab === "settings" || tab === "about" || tab === "drafts") {
    setActiveTab(tab);
  }
});
listen("draftback://draft-saved", refreshDrafts);
listen("draftback://status-changed", refreshStatus);

async function init() {
  try {
    const settings = await invoke("get_settings");
    showAdvanced = Boolean(settings.show_advanced);
    applyTheme(settings.theme || "system");
  } catch (_) {}

  const params = new URLSearchParams(window.location.search);
  const initialTab = params.get("tab");
  setActiveTab(
    initialTab === "settings" || initialTab === "about" ? initialTab : "drafts"
  );
  await refreshStatus();
  await refreshDrafts();
}

init();
