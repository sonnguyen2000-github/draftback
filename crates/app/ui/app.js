const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let currentMode = "telex";
let activeTab = "drafts";
let showAdvanced = false;
let drafts = [];
let selectedIndex = 0;
let searchTimer = null;
const iconCache = new Map();
const iconPending = new Set();

const tabDraftsBtn = document.getElementById("tabDraftsBtn");
const tabSettingsBtn = document.getElementById("tabSettingsBtn");
const searchWrap = document.getElementById("searchWrap");
const searchInput = document.getElementById("searchInput");
const modeGroup = document.getElementById("modeGroup");
const draftsView = document.getElementById("draftsView");
const settingsView = document.getElementById("settingsView");

const draftList = document.getElementById("draftList");
const previewMeta = document.getElementById("previewMeta");
const previewText = document.getElementById("previewText");
const copyBtn = document.getElementById("copyBtn");
const pauseBtn = document.getElementById("pauseBtn");
const permissionBanner = document.getElementById("permissionBanner");
const grantBtn = document.getElementById("grantBtn");
const statusText = document.getElementById("statusText");
const shortcutText = document.getElementById("shortcutText");

const showAdvancedInput = document.getElementById("showAdvancedInput");
const ignoreOptionInput = document.getElementById("ignoreOptionInput");
const ttlHoursInput = document.getElementById("ttlHoursInput");
const maxDiskMbInput = document.getElementById("maxDiskMbInput");
const maxRamMbInput = document.getElementById("maxRamMbInput");
const usageStatsText = document.getElementById("usageStatsText");
const pruneBtn = document.getElementById("pruneBtn");
const clearAllBtn = document.getElementById("clearAllBtn");
const saveSettingsBtn = document.getElementById("saveSettingsBtn");
const settingsSavedHint = document.getElementById("settingsSavedHint");

function formatTime(ms) {
  if (!ms) return "";
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function setActiveTab(tab) {
  activeTab = tab;
  const isDrafts = tab === "drafts";

  tabDraftsBtn.classList.toggle("active", isDrafts);
  tabDraftsBtn.setAttribute("aria-selected", String(isDrafts));
  tabSettingsBtn.classList.toggle("active", !isDrafts);
  tabSettingsBtn.setAttribute("aria-selected", String(!isDrafts));

  draftsView.classList.toggle("hidden", !isDrafts);
  settingsView.classList.toggle("hidden", isDrafts);
  searchWrap.classList.toggle("hidden", !isDrafts);
  modeGroup.classList.toggle("hidden", !isDrafts || !showAdvanced);

  if (isDrafts) {
    searchInput.focus();
  } else {
    refreshStorageStats();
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
    permissionBanner.classList.toggle("hidden", status.accessibility);
    pauseBtn.textContent = status.paused ? "Resume" : "Pause";
    shortcutText.textContent = status.shortcut;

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
    empty.className = "draft-item-snippet";
    empty.style.padding = "12px";
    empty.textContent = "No drafts found";
    draftList.appendChild(empty);
    return;
  }

  drafts.forEach((item, idx) => {
    const li = document.createElement("li");
    li.className = `draft-item${idx === selectedIndex ? " selected" : ""}`;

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
}

function renderPreview() {
  const item = drafts[selectedIndex];
  if (!item) {
    previewMeta.textContent = "Select a draft";
    previewText.textContent = "";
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
  previewMeta.append(createIconEl(item), label);
  previewText.textContent = item.text;
  copyBtn.disabled = false;
}

async function copySelectedAndHide() {
  const item = drafts[selectedIndex];
  if (!item) return;
  await invoke("copy_to_clipboard", { text: item.text });
  await invoke("hide_window");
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

tabDraftsBtn.addEventListener("click", () => setActiveTab("drafts"));
tabSettingsBtn.addEventListener("click", () => setActiveTab("settings"));

document.querySelectorAll(".mode-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    currentMode = btn.dataset.mode;
    document.querySelectorAll(".mode-btn").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    refreshDrafts();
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

saveSettingsBtn.addEventListener("click", async () => {
  const payload = {
    ttl_hours: Number(ttlHoursInput.value) || 48,
    max_disk_mb: Number(maxDiskMbInput.value) || 50,
    max_ram_cache_mb: Number(maxRamMbInput.value) || 16,
    ignore_option_shortcuts: ignoreOptionInput.checked,
    show_advanced: showAdvancedInput.checked,
  };
  const stats = await invoke("update_settings", { settings: payload });
  applyStatsDto(stats);
  await refreshDrafts();
  settingsSavedHint.textContent = "Saved";
  setTimeout(() => {
    settingsSavedHint.textContent = "";
  }, 1500);
});

pruneBtn.addEventListener("click", async () => {
  await invoke("prune_now");
  await refreshStorageStats();
  await refreshDrafts();
});

clearAllBtn.addEventListener("click", async () => {
  if (!confirm("Delete all saved drafts and clear cached icons?")) return;
  await invoke("clear_all_drafts");
  iconCache.clear();
  await refreshStorageStats();
  await refreshDrafts();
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

listen("draftback://open-settings", () => {
  setActiveTab("settings");
});
listen("draftback://draft-saved", refreshDrafts);
listen("draftback://status-changed", refreshStatus);

async function init() {
  try {
    const settings = await invoke("get_settings");
    showAdvanced = Boolean(settings.show_advanced);
  } catch (_) {}

  const params = new URLSearchParams(window.location.search);
  setActiveTab(params.get("tab") === "settings" ? "settings" : "drafts");
  await refreshStatus();
  await refreshDrafts();
}

init();
