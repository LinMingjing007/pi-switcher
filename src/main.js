const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const listen = tauri?.event?.listen;

const state = {
  profiles: [],
  currentConfig: null,
  environment: null,
  editingName: null,
  busy: false,
};

const els = {};

function maskKey(key) {
  if (!key) return "未读取到";
  if (key.length <= 12) return "********";
  return `${key.slice(0, 6)}...${key.slice(-4)}`;
}

function hostFromUrl(url) {
  try {
    return new URL(url).host;
  } catch {
    return url || "未设置";
  }
}

function escapeHtml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function validateProfile(profile) {
  if (!profile.name) return "Profile 名称不能为空";
  if (!profile.base_url) return "Base URL 不能为空";
  if (!profile.base_url.startsWith("http://") && !profile.base_url.startsWith("https://")) {
    return "Base URL 必须以 http:// 或 https:// 开头";
  }
  if (!profile.api_key) return "API Key 不能为空";
  return "";
}

function setStatus(message, tone = "neutral") {
  els.status.textContent = message;
  els.status.dataset.tone = tone;
}

async function withBusy(action, message = "处理中...") {
  if (state.busy) return;
  state.busy = true;
  document.body.classList.add("is-busy");
  setStatus(message);
  try {
    await action();
  } catch (error) {
    setStatus(error?.message || String(error), "danger");
  } finally {
    state.busy = false;
    document.body.classList.remove("is-busy");
  }
}

async function refreshAll(message = "") {
  if (!invoke) {
    throw new Error("Tauri API 未加载：请用 npm run tauri dev 启动，不要直接打开 index.html");
  }
  const [profiles, currentConfig] = await Promise.all([
    invoke("list_profiles"),
    invoke("current_config"),
  ]);
  state.profiles = profiles;
  state.currentConfig = currentConfig;
  state.environment = await invoke("check_environment");
  renderCurrentConfig();
  renderEnvironment();
  renderProfiles();
  await invoke("refresh_tray_menu");
  if (message) setStatus(message, "success");
}

function renderCurrentConfig() {
  const config = state.currentConfig;
  const currentName = config?.current_profile || "未匹配 Profile";
  els.currentProfile.textContent = currentName;
  els.currentBaseUrl.textContent = config?.base_url || "未读取到 openaiBaseUrl";
  els.currentKey.textContent = config?.key_mask || maskKey(config?.api_key || "");
  els.currentDot.dataset.active = config?.current_profile ? "true" : "false";
}

function renderProfiles() {
  els.profileList.innerHTML = "";
  els.emptyState.hidden = state.profiles.length > 0;
  els.profileCount.textContent = `${state.profiles.length} profile${state.profiles.length === 1 ? "" : "s"}`;

  for (const profile of state.profiles) {
    const isCurrent = state.currentConfig?.current_profile === profile.name;
    const card = document.createElement("article");
    card.className = "profile-card";
    card.dataset.current = String(isCurrent);
    card.innerHTML = `
      <div class="profile-main">
        <div class="profile-title-row">
          <h3>${escapeHtml(profile.name)}</h3>
          ${isCurrent ? '<span class="badge">Current</span>' : ""}
        </div>
        <div class="profile-host">${escapeHtml(hostFromUrl(profile.base_url))}</div>
        <div class="profile-url">${escapeHtml(profile.base_url)}</div>
      </div>
      <div class="profile-key">${escapeHtml(maskKey(profile.api_key))}</div>
      <div class="profile-actions">
        <button data-action="apply" data-name="${escapeHtml(profile.name)}">Apply</button>
        <button class="ghost" data-action="test" data-name="${escapeHtml(profile.name)}">Test</button>
        <button class="ghost" data-action="edit" data-name="${escapeHtml(profile.name)}">Edit</button>
        <button class="danger ghost" data-action="delete" data-name="${escapeHtml(profile.name)}">Delete</button>
      </div>
    `;
    els.profileList.appendChild(card);
  }
}

function renderEnvironment() {
  const environment = state.environment;
  const ready = environment?.ready ?? false;
  els.envPanel.hidden = ready;
  els.envMessage.textContent = environment?.message || "无法检查 Pi 配置环境";
  els.initProvider.hidden = ready;
}

function openDialog(profile = null) {
  state.editingName = profile?.name || null;
  els.dialogTitle.textContent = profile ? "Edit Profile" : "Add Profile";
  els.nameInput.value = profile?.name || "";
  els.baseUrlInput.value = profile?.base_url || "";
  els.apiKeyInput.value = profile?.api_key || "";
  els.apiKeyInput.type = "password";
  els.toggleKey.textContent = "Show";
  els.dialog.hidden = false;
  els.nameInput.focus();
}

function closeDialog() {
  els.dialog.hidden = true;
  state.editingName = null;
  els.profileForm.reset();
}

async function saveProfile(event) {
  event.preventDefault();
  const profile = {
    name: els.nameInput.value.trim(),
    base_url: els.baseUrlInput.value.trim(),
    api_key: els.apiKeyInput.value.trim(),
  };
  const validationError = validateProfile(profile);
  if (validationError) {
    setStatus(validationError, "danger");
    return;
  }

  await withBusy(async () => {
    if (state.editingName && state.editingName !== profile.name) {
      await invoke("delete_profile", { name: state.editingName });
    }
    await invoke("save_profile", { profile });
    closeDialog();
    await refreshAll(`已保存 ${profile.name}`);
  }, "保存 profile...");
}

async function saveCurrent() {
  const current = state.currentConfig;
  if (!current?.base_url || !current?.api_key) {
    setStatus("当前 Pi 配置不完整，无法保存", "danger");
    return;
  }
  const name = current.current_profile || hostFromUrl(current.base_url).replaceAll(".", "-");
  await withBusy(async () => {
    await invoke("save_profile", {
      profile: {
        name,
        base_url: current.base_url,
        api_key: current.api_key,
      },
    });
    await refreshAll(`已保存当前配置为 ${name}`);
  }, "保存当前 Pi 配置...");
}

async function initializeProvider() {
  await withBusy(async () => {
    state.environment = await invoke("initialize_openai_provider");
    await refreshAll(state.environment.message);
  }, "初始化 Pi OpenAI Provider...");
}

async function applyProfile(name) {
  await withBusy(async () => {
    await invoke("apply_profile", { name });
    await refreshAll(`已应用 ${name}`);
  }, `应用 ${name}...`);
}

function renderTestResult(target, result) {
  els.testPanel.hidden = false;
  els.testTarget.textContent = result.endpoint || target;
  els.testBadge.textContent = result.ok ? "PASS" : "FAIL";
  els.testBadge.dataset.ok = String(result.ok);
  els.testStatus.textContent = result.status ? `HTTP ${result.status}` : "-";
  els.testLatency.textContent = `${result.elapsed_ms} ms`;
  els.testModels.textContent = Number.isInteger(result.model_count) ? String(result.model_count) : "-";
  els.testMessage.textContent = result.message;
  els.testMessage.dataset.ok = String(result.ok);
}

async function testCurrentConnection() {
  await withBusy(async () => {
    const result = await invoke("test_current_connection");
    renderTestResult("Current", result);
    setStatus(result.message, result.ok ? "success" : "danger");
  }, "测试当前配置...");
}

async function testProfileConnection(name) {
  await withBusy(async () => {
    const result = await invoke("test_profile_connection", { name });
    renderTestResult(name, result);
    setStatus(`${name}: ${result.message}`, result.ok ? "success" : "danger");
  }, `测试 ${name}...`);
}

async function deleteProfile(name) {
  const confirmed = window.confirm(`删除 profile「${name}」？\n不会修改当前 Pi 配置。`);
  if (!confirmed) return;
  await withBusy(async () => {
    await invoke("delete_profile", { name });
    await refreshAll(`已删除 ${name}`);
  }, `删除 ${name}...`);
}

async function exportProfiles() {
  await withBusy(async () => {
    els.importExportText.value = await invoke("export_profiles");
    setStatus("已导出 profiles JSON", "success");
  }, "导出 profiles...");
}

async function importProfiles() {
  const content = els.importExportText.value.trim();
  if (!content) {
    setStatus("请先粘贴 profiles JSON", "danger");
    return;
  }
  await withBusy(async () => {
    await invoke("import_profiles", { content });
    await refreshAll("已导入 profiles");
  }, "导入 profiles...");
}

function findProfile(name) {
  return state.profiles.find((profile) => profile.name === name);
}

function bindEvents() {
  els.addProfile.addEventListener("click", () => openDialog());
  els.closeDialog.addEventListener("click", closeDialog);
  els.cancelDialog.addEventListener("click", closeDialog);
  els.profileForm.addEventListener("submit", saveProfile);
  els.saveCurrent.addEventListener("click", saveCurrent);
  els.initProvider.addEventListener("click", initializeProvider);
  els.initProviderInline.addEventListener("click", initializeProvider);
  els.testCurrent.addEventListener("click", testCurrentConnection);
  els.refreshCurrent.addEventListener("click", () => withBusy(() => refreshAll("已刷新当前配置"), "刷新中..."));
  els.exportProfiles.addEventListener("click", exportProfiles);
  els.importProfiles.addEventListener("click", importProfiles);

  els.toggleKey.addEventListener("click", () => {
    const isHidden = els.apiKeyInput.type === "password";
    els.apiKeyInput.type = isHidden ? "text" : "password";
    els.toggleKey.textContent = isHidden ? "Hide" : "Show";
  });

  els.dialog.addEventListener("click", (event) => {
    if (event.target === els.dialog) closeDialog();
  });

  els.profileList.addEventListener("click", async (event) => {
    const button = event.target.closest("button[data-action]");
    if (!button) return;
    const name = button.dataset.name;
    const action = button.dataset.action;
    if (action === "apply") await applyProfile(name);
    if (action === "test") await testProfileConnection(name);
    if (action === "edit") openDialog(findProfile(name));
    if (action === "delete") await deleteProfile(name);
  });

  window.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !els.dialog.hidden) closeDialog();
  });
}

window.addEventListener("DOMContentLoaded", async () => {
  Object.assign(els, {
    currentDot: document.querySelector("#current-dot"),
    currentProfile: document.querySelector("#current-profile"),
    currentBaseUrl: document.querySelector("#current-base-url"),
    currentKey: document.querySelector("#current-key"),
    envPanel: document.querySelector("#env-panel"),
    envMessage: document.querySelector("#env-message"),
    profileList: document.querySelector("#profile-list"),
    profileCount: document.querySelector("#profile-count"),
    emptyState: document.querySelector("#empty-state"),
    addProfile: document.querySelector("#add-profile"),
    saveCurrent: document.querySelector("#save-current"),
    initProvider: document.querySelector("#init-provider"),
    initProviderInline: document.querySelector("#init-provider-inline"),
    testCurrent: document.querySelector("#test-current"),
    refreshCurrent: document.querySelector("#refresh-current"),
    testPanel: document.querySelector("#test-panel"),
    testTarget: document.querySelector("#test-target"),
    testBadge: document.querySelector("#test-badge"),
    testStatus: document.querySelector("#test-status"),
    testLatency: document.querySelector("#test-latency"),
    testModels: document.querySelector("#test-models"),
    testMessage: document.querySelector("#test-message"),
    exportProfiles: document.querySelector("#export-profiles"),
    importProfiles: document.querySelector("#import-profiles"),
    importExportText: document.querySelector("#import-export-text"),
    status: document.querySelector("#status"),
    dialog: document.querySelector("#profile-dialog"),
    profileForm: document.querySelector("#profile-form"),
    dialogTitle: document.querySelector("#dialog-title"),
    closeDialog: document.querySelector("#close-dialog"),
    cancelDialog: document.querySelector("#cancel-dialog"),
    nameInput: document.querySelector("#profile-name"),
    baseUrlInput: document.querySelector("#profile-base-url"),
    apiKeyInput: document.querySelector("#profile-api-key"),
    toggleKey: document.querySelector("#toggle-key"),
  });

  bindEvents();
  if (listen) {
    await listen("pi-switcher-refresh", () => {
      withBusy(() => refreshAll("托盘操作已同步"), "同步托盘操作...");
    });
  }
  await withBusy(() => refreshAll(), "读取 Pi 配置...");
});
