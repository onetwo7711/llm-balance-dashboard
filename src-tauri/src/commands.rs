//! IPC 命令：对应 Electron 版的 preload 通道与本地 HTTP 接口。

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use balance_core::config::{
    apply_config_patch, provider_ids, provider_name, public_config, read_config, write_config,
};
use balance_core::error::{error_payload, ErrorPayload};
use balance_core::providers::{query_provider, BreakdownRow, Quota};

use crate::windows::{self, ShortcutInfo, ShortcutStatus, StateStore};

pub struct AppState {
    pub client: reqwest::Client,
}

/// 单个平台的查询结果，字段名与前端约定一致
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceItem {
    pub platform: String,
    pub name: String,
    pub ok: bool,
    pub kind: String,
    pub balance: Option<String>,
    pub currency: String,
    pub available: Option<bool>,
    pub breakdown: Vec<BreakdownRow>,
    pub quota: Option<Quota>,
    pub source: String,
    pub updated_at: Option<String>,
    pub latency_ms: i64,
    pub error: Option<ErrorPayload>,
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

async fn build_item(client: &reqwest::Client, id: String, config: Value) -> BalanceItem {
    let started = std::time::Instant::now();
    let cfg = config.get(&id).cloned().unwrap_or(Value::Null);
    let fallback_currency = if id == "glm" {
        cfg.get("currency")
            .and_then(|v| v.as_str())
            .unwrap_or("CNY")
            .to_string()
    } else {
        "CNY".to_string()
    };
    let name = provider_name(&id);

    match query_provider(client, &id, &cfg).await {
        Ok(result) => {
            BalanceItem {
                platform: id,
                name,
                ok: true,
                kind: result.kind,
                balance: result.balance,
                currency: if result.currency.is_empty() {
                    fallback_currency
                } else {
                    result.currency
                },
                available: Some(result.available),
                breakdown: result.breakdown,
                quota: result.quota,
                source: result.source,
                updated_at: Some(now_iso()),
                latency_ms: started.elapsed().as_millis() as i64,
                error: None,
            }
        }
        Err(err) => {
            crate::log::write(&format!(
                "查询失败 {id}：{} {}",
                err.code.as_str(),
                err.detail
            ));
            BalanceItem {
                platform: id,
                name,
                ok: false,
                kind: "balance".to_string(),
                balance: None,
                currency: fallback_currency,
                available: None,
                breakdown: Vec::new(),
                quota: None,
                source: String::new(),
                updated_at: None,
                latency_ms: started.elapsed().as_millis() as i64,
                error: Some(error_payload(&err)),
            }
        }
    }
}

// ---------------------------------------------------------------- 配置与余额

#[tauri::command]
pub fn get_config() -> Value {
    public_config(&read_config())
}

#[tauri::command]
pub fn set_config(patch: Value) -> Result<Value, ErrorPayload> {
    let next = apply_config_patch(&read_config(), &patch).map_err(|e| error_payload(&e))?;
    write_config(&next).map_err(|e| error_payload(&e))?;
    Ok(json!({ "ok": true, "config": public_config(&next) }))
}

/// 并发查询各平台，单个平台失败不影响其他平台
#[tauri::command]
pub async fn get_balances(app: AppHandle, only: Option<String>) -> Result<Value, ErrorPayload> {
    let client = app.state::<AppState>().client.clone();
    let config = read_config();
    let ids: Vec<String> = provider_ids()
        .into_iter()
        .filter(|id| only.as_ref().map(|o| o == id).unwrap_or(true))
        .collect();

    let mut handles = Vec::with_capacity(ids.len());
    for id in ids {
        let client = client.clone();
        let cfg = config.clone();
        handles.push(tokio::spawn(
            async move { build_item(&client, id, cfg).await },
        ));
    }

    let mut items = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(item) = handle.await {
            items.push(item);
        }
    }

    Ok(json!({ "serverTime": now_iso(), "items": items }))
}

// ---------------------------------------------------------------- 窗口控制

#[tauri::command]
pub fn float_toggle(app: AppHandle) -> bool {
    windows::toggle_float(&app)
}

/// 悬浮窗「隐藏」按钮：直接销毁窗口释放内存
#[tauri::command]
pub fn float_hide(app: AppHandle) -> bool {
    windows::destroy_float(&app);
    true
}

#[tauri::command]
pub fn float_open_solo(app: AppHandle) -> bool {
    if app.get_webview_window(windows::FLOAT_LABEL).is_none() {
        let _ = windows::create_float(&app);
    }
    if let Some(win) = app.get_webview_window(windows::MAIN_LABEL) {
        let _ = win.close();
    }
    true
}

#[tauri::command]
pub fn float_set_opacity(app: AppHandle, value: f64) -> f64 {
    windows::set_float_opacity(&app, value)
}

#[tauri::command]
pub fn float_set_always_on_top(app: AppHandle, value: bool) -> bool {
    windows::set_float_always_on_top(&app, value)
}

#[tauri::command]
pub fn float_get_state(app: AppHandle) -> Value {
    let (opacity, always_on_top) = app
        .try_state::<StateStore>()
        .and_then(|s| s.0.lock().ok().map(|g| (g.float.opacity, g.float.always_on_top)))
        .unwrap_or((0.95, true));
    let shortcuts: Vec<ShortcutInfo> = app
        .try_state::<ShortcutStatus>()
        .and_then(|s| s.0.lock().ok().map(|g| g.clone()))
        .unwrap_or_default();
    json!({
        "opacity": opacity,
        "alwaysOnTop": always_on_top,
        "opacitySupported": true,
        "shortcuts": shortcuts,
    })
}

#[tauri::command]
pub fn window_show_main(app: AppHandle) -> bool {
    windows::show_main(&app);
    true
}

#[tauri::command]
pub fn shortcut_status(app: AppHandle) -> Vec<ShortcutInfo> {
    app.try_state::<ShortcutStatus>()
        .and_then(|s| s.0.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// 筛选变更广播给所有窗口，使主窗口与悬浮窗保持同步
#[tauri::command]
pub fn notify_filters(app: AppHandle, filters: Vec<String>) {
    windows::broadcast_filters(&app, filters);
}

#[tauri::command]
pub fn app_retry(app: AppHandle) -> bool {
    if let Some(win) = app.get_webview_window(windows::MAIN_LABEL) {
        let _ = win.eval("window.location.reload()");
    }
    true
}

#[tauri::command]
pub fn app_quit(app: AppHandle) -> bool {
    windows::save_state(&app);
    app.exit(0);
    true
}

/// 在系统默认浏览器中打开链接，仅允许 http/https
#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("仅允许打开 http 或 https 链接".to_string());
    }
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let program = "xdg-open";

    std::process::Command::new(program)
        .arg(&url)
        .spawn()
        .map_err(|e| format!("无法打开浏览器：{e}"))?;
    Ok(())
}

/// 查询用量明细，与余额查询相互独立（目前仅智谱与 DeepSeek 支持）
#[tauri::command]
pub async fn get_usage(
    app: AppHandle,
    platform: String,
    days: Option<i64>,
) -> Result<Value, ErrorPayload> {
    let client = app.state::<AppState>().client.clone();
    let config = read_config();
    let cfg = config.get(&platform).cloned().unwrap_or(Value::Null);
    let range = days.unwrap_or(30).clamp(1, 366);
    match balance_core::usage::query_usage(&client, &platform, &cfg, range).await {
        Ok(result) => Ok(serde_json::to_value(result).unwrap_or(Value::Null)),
        Err(err) => Err(error_payload(&err)),
    }
}
