use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{
    command,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager,
};

const TRAY_ID: &str = "pi-switcher-tray";

#[derive(Serialize, Deserialize, Clone)]
struct Profile {
    name: String,
    base_url: String,
    api_key: String,
}

#[derive(Serialize)]
struct CurrentConfig {
    base_url: String,
    api_key: String,
    key_mask: String,
    current_profile: Option<String>,
    config_writable: bool,
    file_statuses: Vec<FileStatus>,
    last_applied_profile: Option<String>,
    last_applied_at: Option<u64>,
}

#[derive(Serialize)]
struct FileStatus {
    label: String,
    path: String,
    exists: bool,
    writable: bool,
}

#[derive(Serialize)]
struct ConnectionTestResult {
    ok: bool,
    status: Option<u16>,
    elapsed_ms: u128,
    endpoint: String,
    model_count: Option<usize>,
    message: String,
}

#[derive(Serialize)]
struct EnvironmentStatus {
    ready: bool,
    message: String,
    file_statuses: Vec<FileStatus>,
}

#[derive(Serialize, Deserialize)]
struct StoredProfiles {
    profiles: Vec<Profile>,
}

#[derive(Serialize, Deserialize, Default)]
struct SwitcherState {
    last_applied_profile: Option<String>,
    last_applied_at: Option<u64>,
}

fn pi_dir() -> Result<PathBuf, String> {
    dirs::home_dir()
        .map(|home| home.join(".pi/agent"))
        .ok_or_else(|| "无法定位 HOME 目录".to_string())
}

fn profiles_path() -> Result<PathBuf, String> {
    Ok(pi_dir()?.join("profiles.json"))
}

fn switcher_state_path() -> Result<PathBuf, String> {
    Ok(pi_dir()?.join("pi-switcher-state.json"))
}

fn settings_path() -> Result<PathBuf, String> {
    Ok(pi_dir()?.join("settings.json"))
}

fn router_path() -> Result<PathBuf, String> {
    Ok(pi_dir()?.join("router-provider/extensions/router-provider.ts"))
}

fn auth_path() -> Result<PathBuf, String> {
    Ok(pi_dir()?.join("auth.json"))
}

fn router_template(base_url: &str) -> String {
    format!(
        r#"import type {{ ExtensionAPI }} from "@earendil-works/pi-coding-agent";

export default function (pi: ExtensionAPI) {{
  pi.registerProvider("openai", {{
    baseUrl: process.env.PI_OPENAI_BASE_URL ?? "{base_url}",
    api: "openai-completions",
  }});
}}
"#
    )
}

fn read_json_file(path: &Path, label: &str) -> Result<serde_json::Value, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("读取 {label} 失败：{} ({})", err, path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("解析 {label} 失败：{err}"))
}

fn write_json_file(path: &Path, value: &serde_json::Value, label: &str) -> Result<(), String> {
    fs::write(
        path,
        serde_json::to_string_pretty(value).map_err(|err| format!("序列化 {label} 失败：{err}"))?,
    )
    .map_err(|err| format!("写入 {label} 失败：{} ({})", err, path.display()))
}

fn read_profiles() -> Result<Vec<Profile>, String> {
    let path = profiles_path()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(&path)
        .map_err(|err| format!("读取 profiles.json 失败：{} ({})", err, path.display()))?;
    let stored: StoredProfiles =
        serde_json::from_str(&content).map_err(|err| format!("解析 profiles.json 失败：{err}"))?;
    let mut profiles = stored.profiles;
    for profile in &profiles {
        validate_profile(profile)?;
    }
    profiles.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(profiles)
}

fn write_profiles(profiles: &[Profile]) -> Result<(), String> {
    let path = profiles_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("创建 Pi 配置目录失败：{} ({})", err, parent.display()))?;
    }
    let mut sorted = profiles.to_vec();
    sorted.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    let stored = StoredProfiles { profiles: sorted };
    fs::write(
        &path,
        serde_json::to_string_pretty(&stored)
            .map_err(|err| format!("序列化 profiles.json 失败：{err}"))?,
    )
    .map_err(|err| format!("写入 profiles.json 失败：{} ({})", err, path.display()))
}

fn read_switcher_state() -> Result<SwitcherState, String> {
    let path = switcher_state_path()?;
    if !path.exists() {
        return Ok(SwitcherState::default());
    }
    let content = fs::read_to_string(&path)
        .map_err(|err| format!("读取 pi-switcher-state.json 失败：{err}"))?;
    serde_json::from_str(&content).map_err(|err| format!("解析 pi-switcher-state.json 失败：{err}"))
}

fn write_switcher_state(state: &SwitcherState) -> Result<(), String> {
    let path = switcher_state_path()?;
    fs::write(
        &path,
        serde_json::to_string_pretty(state)
            .map_err(|err| format!("序列化 pi-switcher-state.json 失败：{err}"))?,
    )
    .map_err(|err| format!("写入 pi-switcher-state.json 失败：{} ({})", err, path.display()))
}

fn validate_profile(profile: &Profile) -> Result<(), String> {
    if profile.name.trim().is_empty() {
        return Err("Profile 名称不能为空".to_string());
    }
    if profile.base_url.trim().is_empty() {
        return Err("Base URL 不能为空".to_string());
    }
    if !(profile.base_url.starts_with("http://") || profile.base_url.starts_with("https://")) {
        return Err("Base URL 必须以 http:// 或 https:// 开头".to_string());
    }
    if profile
        .base_url
        .chars()
        .any(|char| matches!(char, '"' | '\'' | '\n' | '\r'))
    {
        return Err("Base URL 不能包含引号或换行".to_string());
    }
    if profile.api_key.trim().is_empty() {
        return Err("API Key 不能为空".to_string());
    }
    Ok(())
}

fn mask_key(key: &str) -> String {
    if key.is_empty() {
        return "未读取到".to_string();
    }
    if key.len() <= 12 {
        return "********".to_string();
    }
    format!("{}...{}", &key[..6], &key[key.len() - 4..])
}

fn file_status(label: &str, path: &Path) -> FileStatus {
    let exists = path.exists();
    let writable = path
        .metadata()
        .map(|metadata| !metadata.permissions().readonly())
        .unwrap_or(false);
    FileStatus {
        label: label.to_string(),
        path: path.display().to_string(),
        exists,
        writable,
    }
}

fn environment_status() -> Result<EnvironmentStatus, String> {
    let settings_path = settings_path()?;
    let router_path = router_path()?;
    let auth_path = auth_path()?;
    let file_statuses = vec![
        file_status("settings.json", &settings_path),
        file_status("router-provider.ts", &router_path),
        file_status("auth.json", &auth_path),
    ];
    let missing: Vec<String> = file_statuses
        .iter()
        .filter(|status| !status.exists)
        .map(|status| status.label.clone())
        .collect();
    let ready = missing.is_empty();
    let message = if ready {
        "Pi OpenAI Provider 配置已就绪".to_string()
    } else {
        format!("缺少配置：{}", missing.join(", "))
    };
    Ok(EnvironmentStatus {
        ready,
        message,
        file_statuses,
    })
}

fn backup_file(path: &Path, label: &str) -> Result<(), String> {
    let backup_path = path.with_extension(format!(
        "{}.bak",
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
    ));
    fs::copy(path, &backup_path).map_err(|err| {
        format!(
            "备份 {label} 失败：{} ({} -> {})",
            err,
            path.display(),
            backup_path.display()
        )
    })?;
    Ok(())
}

fn current_epoch_seconds() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|err| format!("读取系统时间失败：{err}"))
}

fn read_current_pair() -> Result<(String, String), String> {
    let settings_path = settings_path()?;
    let auth_path = auth_path()?;
    let settings = if settings_path.exists() {
        read_json_file(&settings_path, "settings.json")?
    } else {
        serde_json::json!({})
    };
    let auth = if auth_path.exists() {
        read_json_file(&auth_path, "auth.json")?
    } else {
        serde_json::json!({})
    };
    Ok((
        settings["openaiBaseUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        auth["openai"]["key"].as_str().unwrap_or_default().to_string(),
    ))
}

fn init_openai_provider_config() -> Result<EnvironmentStatus, String> {
    let pi_dir = pi_dir()?;
    fs::create_dir_all(&pi_dir)
        .map_err(|err| format!("创建 Pi 配置目录失败：{} ({})", err, pi_dir.display()))?;

    let settings_path = settings_path()?;
    let auth_path = auth_path()?;
    let router_path = router_path()?;
    let router_dir = router_path
        .parent()
        .ok_or_else(|| "无法定位 router-provider 目录".to_string())?;
    fs::create_dir_all(router_dir).map_err(|err| {
        format!(
            "创建 router-provider 目录失败：{} ({})",
            err,
            router_dir.display()
        )
    })?;

    let mut settings = if settings_path.exists() {
        read_json_file(&settings_path, "settings.json")?
    } else {
        serde_json::json!({})
    };
    if !settings.is_object() {
        settings = serde_json::json!({});
    }
    if settings["openaiBaseUrl"].as_str().unwrap_or_default().is_empty() {
        settings["openaiBaseUrl"] = serde_json::Value::String("https://ai.router.team/v1".to_string());
    }
    if settings["defaultProvider"].as_str().unwrap_or_default().is_empty() {
        settings["defaultProvider"] = serde_json::Value::String("openai".to_string());
    }
    write_json_file(&settings_path, &settings, "settings.json")?;

    let mut auth = if auth_path.exists() {
        read_json_file(&auth_path, "auth.json")?
    } else {
        serde_json::json!({})
    };
    if !auth.is_object() {
        auth = serde_json::json!({});
    }
    if auth["openai"]["key"].as_str().unwrap_or_default().is_empty() {
        auth["openai"] = serde_json::json!({
            "type": "api_key",
            "key": ""
        });
    }
    write_json_file(&auth_path, &auth, "auth.json")?;

    if !router_path.exists() {
        let base_url = settings["openaiBaseUrl"]
            .as_str()
            .unwrap_or("https://ai.router.team/v1");
        fs::write(&router_path, router_template(base_url)).map_err(|err| {
            format!(
                "写入 router-provider.ts 失败：{} ({})",
                err,
                router_path.display()
            )
        })?;
    }

    environment_status()
}

fn find_current_profile(profiles: &[Profile], base_url: &str, api_key: &str) -> Option<String> {
    profiles
        .iter()
        .find(|profile| profile.base_url == base_url && profile.api_key == api_key)
        .map(|profile| profile.name.clone())
}

fn build_router_text(router_text: &str, base_url: &str) -> Result<String, String> {
    let mut replaced = false;
    let mut router_lines: Vec<String> = router_text.lines().map(|line| line.to_string()).collect();
    for line in &mut router_lines {
        if line.contains("baseUrl: process.env.PI_OPENAI_BASE_URL ??") {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            *line = format!(r#"{indent}baseUrl: process.env.PI_OPENAI_BASE_URL ?? "{base_url}", "#);
            replaced = true;
            break;
        }
    }
    if !replaced {
        return Err("router-provider.ts 中找不到 baseUrl 行".to_string());
    }
    Ok(router_lines.join("\n") + "\n")
}

fn set_openai_key(auth_value: &mut serde_json::Value, api_key: &str) {
    if !auth_value.is_object() {
        *auth_value = serde_json::json!({});
    }
    auth_value["openai"] = serde_json::json!({
        "type": "api_key",
        "key": api_key
    });
}

fn models_endpoint(base_url: &str) -> String {
    let normalized = base_url.trim_end_matches('/');
    if normalized.ends_with("/v1") {
        format!("{normalized}/models")
    } else {
        format!("{normalized}/v1/models")
    }
}

fn parse_http_status(output: &str) -> Option<u16> {
    output
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("__HTTP_STATUS__:"))
        .and_then(|status| status.parse::<u16>().ok())
}

fn parse_response_body(output: &str) -> &str {
    output
        .rsplit_once("__HTTP_STATUS__:")
        .map(|(body, _)| body.trim())
        .unwrap_or(output.trim())
}

fn count_models(body: &str) -> Option<usize> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value["data"].as_array().map(|models| models.len())
}

fn test_connection_pair(base_url: &str, api_key: &str) -> Result<ConnectionTestResult, String> {
    if base_url.trim().is_empty() {
        return Err("Base URL 为空，无法测试".to_string());
    }
    if api_key.trim().is_empty() {
        return Err("API Key 为空，无法测试".to_string());
    }

    let endpoint = models_endpoint(base_url);
    let started = SystemTime::now();
    let output = Command::new("curl")
        .arg("--silent")
        .arg("--show-error")
        .arg("--location")
        .arg("--max-time")
        .arg("20")
        .arg("--connect-timeout")
        .arg("8")
        .arg("--write-out")
        .arg("\n__HTTP_STATUS__:%{http_code}")
        .arg("--header")
        .arg(format!("Authorization: Bearer {api_key}"))
        .arg("--header")
        .arg("Content-Type: application/json")
        .arg(&endpoint)
        .output()
        .map_err(|err| format!("启动 curl 失败：{err}"))?;

    let elapsed_ms = started
        .elapsed()
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let status = parse_http_status(&stdout);
    let body = parse_response_body(&stdout);
    let model_count = count_models(body);
    let ok = output.status.success() && status.map(|code| (200..300).contains(&code)).unwrap_or(false);
    let message = if ok {
        match model_count {
            Some(count) => format!("连接成功，读取到 {count} 个模型"),
            None => "连接成功，但响应不是标准 models 列表".to_string(),
        }
    } else if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else if let Some(status) = status {
        let short_body: String = body.chars().take(220).collect();
        format!("HTTP {status}: {short_body}")
    } else {
        "请求失败，未获得 HTTP 状态码".to_string()
    };

    Ok(ConnectionTestResult {
        ok,
        status,
        elapsed_ms,
        endpoint,
        model_count,
        message,
    })
}

fn apply_profile_by_name(name: &str) -> Result<Profile, String> {
    let profiles = read_profiles()?;
    let profile = profiles
        .into_iter()
        .find(|item| item.name == name)
        .ok_or_else(|| "找不到该 profile".to_string())?;
    validate_profile(&profile)?;

    let settings_path = settings_path()?;
    let router_path = router_path()?;
    let auth_path = auth_path()?;

    let mut settings_value = read_json_file(&settings_path, "settings.json")?;
    let router_text = fs::read_to_string(&router_path).map_err(|err| {
        format!(
            "读取 router-provider.ts 失败：{} ({})",
            err,
            router_path.display()
        )
    })?;
    let mut auth_value = read_json_file(&auth_path, "auth.json")?;
    let router_output = build_router_text(&router_text, &profile.base_url)?;

    settings_value["openaiBaseUrl"] = serde_json::Value::String(profile.base_url.clone());
    set_openai_key(&mut auth_value, &profile.api_key);

    backup_file(&settings_path, "settings.json")?;
    backup_file(&router_path, "router-provider.ts")?;
    backup_file(&auth_path, "auth.json")?;

    write_json_file(&settings_path, &settings_value, "settings.json")?;
    fs::write(&router_path, router_output).map_err(|err| {
        format!(
            "写入 router-provider.ts 失败：{} ({})",
            err,
            router_path.display()
        )
    })?;
    write_json_file(&auth_path, &auth_value, "auth.json")?;

    write_switcher_state(&SwitcherState {
        last_applied_profile: Some(profile.name.clone()),
        last_applied_at: Some(current_epoch_seconds()?),
    })?;

    Ok(profile)
}

fn tray_label(profile: &Profile, current_profile: Option<&str>) -> String {
    let marker = if current_profile == Some(profile.name.as_str()) {
        "✓ "
    } else {
        ""
    };
    format!("{marker}{}  {}", profile.name, profile.base_url)
}

fn refresh_tray(app: &AppHandle) -> Result<(), String> {
    let menu = build_tray_menu(app)?;
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_menu(Some(menu));
        let (base_url, api_key) = read_current_pair().unwrap_or_default();
        let current = find_current_profile(&read_profiles().unwrap_or_default(), &base_url, &api_key);
        let title = current.unwrap_or_else(|| "未匹配 profile".to_string());
        let tooltip = if base_url.is_empty() {
            "Pi Switcher".to_string()
        } else {
            format!("Pi Switcher · {title} · {base_url}")
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
    Ok(())
}

fn build_tray_menu(app: &AppHandle) -> Result<Menu<tauri::Wry>, String> {
    let show = MenuItem::with_id(app, "show", "Open Pi Switcher", true, None::<&str>)
        .map_err(|err| err.to_string())?;
    let refresh = MenuItem::with_id(app, "refresh", "Refresh Current Config", true, None::<&str>)
        .map_err(|err| err.to_string())?;
    let quit =
        MenuItem::with_id(app, "quit", "Quit", true, None::<&str>).map_err(|err| err.to_string())?;
    let separator = PredefinedMenuItem::separator(app).map_err(|err| err.to_string())?;
    let separator_two = PredefinedMenuItem::separator(app).map_err(|err| err.to_string())?;
    let menu = Menu::with_items(app, &[&show, &refresh, &separator]).map_err(|err| err.to_string())?;

    let (base_url, api_key) = read_current_pair().unwrap_or_default();
    let profiles = read_profiles().unwrap_or_default();
    let current_profile = find_current_profile(&profiles, &base_url, &api_key);

    if profiles.is_empty() {
        let empty = MenuItem::with_id(app, "empty", "No profiles saved", false, None::<&str>)
            .map_err(|err| err.to_string())?;
        menu.append(&empty).map_err(|err| err.to_string())?;
    } else {
        for profile in profiles.iter().take(18) {
            let item = MenuItem::with_id(
                app,
                format!("profile::{}", profile.name),
                tray_label(profile, current_profile.as_deref()),
                true,
                None::<&str>,
            )
            .map_err(|err| err.to_string())?;
            menu.append(&item).map_err(|err| err.to_string())?;
        }
    }

    menu.append(&separator_two).map_err(|err| err.to_string())?;
    menu.append(&quit).map_err(|err| err.to_string())?;
    Ok(menu)
}

#[command]
fn list_profiles() -> Result<Vec<Profile>, String> {
    read_profiles()
}

#[command]
fn current_config() -> Result<CurrentConfig, String> {
    let settings_path = settings_path()?;
    let router_path = router_path()?;
    let auth_path = auth_path()?;
    let (base_url, api_key) = read_current_pair()?;
    let profiles = read_profiles()?;
    let switcher_state = read_switcher_state()?;
    let file_statuses = vec![
        file_status("settings.json", &settings_path),
        file_status("router-provider.ts", &router_path),
        file_status("auth.json", &auth_path),
    ];
    let config_writable = file_statuses
        .iter()
        .all(|status| status.exists && status.writable);

    Ok(CurrentConfig {
        current_profile: find_current_profile(&profiles, &base_url, &api_key),
        key_mask: mask_key(&api_key),
        base_url,
        api_key,
        config_writable,
        file_statuses,
        last_applied_profile: switcher_state.last_applied_profile,
        last_applied_at: switcher_state.last_applied_at,
    })
}

#[command]
fn check_environment() -> Result<EnvironmentStatus, String> {
    environment_status()
}

#[command]
fn initialize_openai_provider(app: AppHandle) -> Result<EnvironmentStatus, String> {
    let status = init_openai_provider_config()?;
    let _ = refresh_tray(&app);
    Ok(status)
}

#[command]
fn save_profile(app: AppHandle, profile: Profile) -> Result<Vec<Profile>, String> {
    validate_profile(&profile)?;
    let mut profiles = read_profiles()?;
    if let Some(existing) = profiles.iter_mut().find(|item| item.name == profile.name) {
        *existing = profile;
    } else {
        profiles.push(profile);
    }

    write_profiles(&profiles)?;
    let _ = refresh_tray(&app);
    read_profiles()
}

#[command]
fn delete_profile(app: AppHandle, name: String) -> Result<Vec<Profile>, String> {
    let mut profiles = read_profiles()?;
    profiles.retain(|profile| profile.name != name);

    write_profiles(&profiles)?;
    let _ = refresh_tray(&app);
    read_profiles()
}

#[command]
fn export_profiles() -> Result<String, String> {
    let stored = StoredProfiles {
        profiles: read_profiles()?,
    };
    serde_json::to_string_pretty(&stored).map_err(|err| err.to_string())
}

#[command]
fn import_profiles(app: AppHandle, content: String) -> Result<Vec<Profile>, String> {
    let imported: StoredProfiles =
        serde_json::from_str(&content).map_err(|err| format!("导入 JSON 解析失败：{err}"))?;
    for profile in &imported.profiles {
        validate_profile(profile)?;
    }
    write_profiles(&imported.profiles)?;
    let _ = refresh_tray(&app);
    read_profiles()
}

#[command]
fn apply_profile(app: AppHandle, name: String) -> Result<Profile, String> {
    let profile = apply_profile_by_name(&name)?;
    let _ = refresh_tray(&app);
    Ok(profile)
}

#[command]
fn refresh_tray_menu(app: AppHandle) -> Result<(), String> {
    refresh_tray(&app)
}

#[command]
fn test_current_connection() -> Result<ConnectionTestResult, String> {
    let (base_url, api_key) = read_current_pair()?;
    test_connection_pair(&base_url, &api_key)
}

#[command]
fn test_profile_connection(name: String) -> Result<ConnectionTestResult, String> {
    let profiles = read_profiles()?;
    let profile = profiles
        .into_iter()
        .find(|item| item.name == name)
        .ok_or_else(|| "找不到该 profile".to_string())?;
    validate_profile(&profile)?;
    test_connection_pair(&profile.base_url, &profile.api_key)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let menu = build_tray_menu(app.handle())
                .map_err(|err| tauri::Error::Setup(Box::<dyn std::error::Error>::from(err).into()))?;
            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .menu(&menu)
                .tooltip("Pi Switcher")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                    "refresh" => {
                        let _ = refresh_tray(app);
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("pi-switcher-refresh", ());
                        }
                    }
                    "quit" => app.exit(0),
                    id if id.starts_with("profile::") => {
                        let profile_name = id.trim_start_matches("profile::");
                        let _ = apply_profile_by_name(profile_name);
                        let _ = refresh_tray(app);
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("pi-switcher-refresh", ());
                        }
                    }
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_profiles,
            current_config,
            check_environment,
            initialize_openai_provider,
            save_profile,
            delete_profile,
            export_profiles,
            import_profiles,
            apply_profile,
            refresh_tray_menu,
            test_current_connection,
            test_profile_connection
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_base_url_replacement_keeps_shape() {
        let input = r#"export const provider = {
  baseUrl: process.env.PI_OPENAI_BASE_URL ?? "https://old.example/v1",
}"#;
        let output = build_router_text(input, "https://new.example/v1").unwrap();
        assert!(output.contains(
            r#"baseUrl: process.env.PI_OPENAI_BASE_URL ?? "https://new.example/v1","#
        ));
    }

    #[test]
    fn set_openai_key_does_not_modify_openai_codex() {
        let mut value = serde_json::json!({
            "openai": {
                "type": "api_key",
                "key": "old-openai"
            },
            "openai-codex": {
                "type": "api_key",
                "key": "keep-codex"
            }
        });

        set_openai_key(&mut value, "new-openai");

        assert_eq!(value["openai"]["key"], "new-openai");
        assert_eq!(value["openai-codex"]["key"], "keep-codex");
    }

    #[test]
    fn validates_profile_url_scheme() {
        let profile = Profile {
            name: "bad".to_string(),
            base_url: "gateway.example/v1".to_string(),
            api_key: "sk-test".to_string(),
        };

        assert!(validate_profile(&profile).is_err());
    }
}
