//! 窗口管理：主窗口与悬浮窗、状态记忆、全局快捷键、菜单与跨窗口广播。
//!
//! 悬浮窗采用「用完销毁」：隐藏或切换时直接销毁窗口实例，再次唤起时按记忆的
//! 位置、尺寸、透明度与置顶状态重建，避免常驻占用内存。

use std::fs;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::menu::{MenuBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use balance_core::config::data_dir;

pub const MAIN_LABEL: &str = "main";
pub const FLOAT_LABEL: &str = "float";

const MAIN_MIN_WIDTH: f64 = 720.0;
const MAIN_MIN_HEIGHT: f64 = 520.0;
const FLOAT_MIN_WIDTH: f64 = 280.0;
const FLOAT_MIN_HEIGHT: f64 = 260.0;

// ---------------------------------------------------------------- 状态记忆

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bounds {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FloatState {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    pub opacity: f64,
    pub always_on_top: bool,
}

/// 与 Electron 版 window-state.json 结构一致，迁移后沿用原文件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowState {
    pub main: Bounds,
    pub float: FloatState,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            main: Bounds {
                width: 1120.0,
                height: 780.0,
                x: None,
                y: None,
            },
            float: FloatState {
                width: 400.0,
                height: 520.0,
                x: None,
                y: None,
                opacity: 0.95,
                always_on_top: true,
            },
        }
    }
}

pub struct StateStore(pub Mutex<WindowState>);

#[derive(Debug, Clone, Serialize)]
pub struct ShortcutInfo {
    pub accelerator: String,
    pub ok: bool,
}

pub struct ShortcutStatus(pub Mutex<Vec<ShortcutInfo>>);

fn state_file() -> std::path::PathBuf {
    data_dir().join("window-state.json")
}

pub fn load_state() -> WindowState {
    let saved: Option<WindowState> = fs::read_to_string(state_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    match saved {
        Some(s) => WindowState {
            main: Bounds {
                width: s.main.width,
                height: s.main.height,
                x: s.main.x,
                y: s.main.y,
            },
            float: FloatState {
                width: s.float.width,
                height: s.float.height,
                x: s.float.x,
                y: s.float.y,
                opacity: clamp_opacity(s.float.opacity),
                always_on_top: s.float.always_on_top,
            },
        },
        None => WindowState::default(),
    }
}

pub fn save_state(app: &AppHandle) {
    let Some(store) = app.try_state::<StateStore>() else {
        return;
    };
    let Ok(state) = store.0.lock() else {
        return;
    };
    let dir = data_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(&*state) {
        let _ = fs::write(state_file(), text);
    }
}

pub fn clamp_opacity(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.95;
    }
    value.clamp(0.3, 1.0)
}

/// 记录窗口当前位置与尺寸（逻辑像素，与 Electron 的 getBounds 对齐）
fn remember_bounds(app: &AppHandle, label: &str) {
    let Some(win) = app.get_webview_window(label) else {
        return;
    };
    let scale = win.scale_factor().unwrap_or(1.0);
    let size = win.inner_size().ok();
    let pos = win.outer_position().ok();

    let Some(store) = app.try_state::<StateStore>() else {
        return;
    };
    let Ok(mut state) = store.0.lock() else {
        return;
    };

    let width = size.map(|s| s.width as f64 / scale);
    let height = size.map(|s| s.height as f64 / scale);
    let x = pos.map(|p| p.x as f64 / scale);
    let y = pos.map(|p| p.y as f64 / scale);

    if label == MAIN_LABEL {
        if let (Some(w), Some(h)) = (width, height) {
            state.main.width = w;
            state.main.height = h;
        }
        state.main.x = x;
        state.main.y = y;
    } else if label == FLOAT_LABEL {
        if let (Some(w), Some(h)) = (width, height) {
            state.float.width = w;
            state.float.height = h;
        }
        state.float.x = x;
        state.float.y = y;
    }
    drop(state);
    save_state(app);
}

// ---------------------------------------------------------------- 窗口创建

pub fn create_main(app: &AppHandle) -> tauri::Result<()> {
    crate::log::write("create_main 开始");
    if app.get_webview_window(MAIN_LABEL).is_some() {
        crate::log::write("主窗口已存在，跳过创建");
        return Ok(());
    }
    let bounds = {
        let store = app.state::<StateStore>();
        let state = store
            .0
            .lock()
            .map_err(|_| tauri::Error::Io(std::io::Error::other("窗口状态锁已损坏")))?;
        state.main.clone()
    };

    let mut builder = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::App("index.html".into()))
        .title("大模型余额看板")
        .inner_size(bounds.width, bounds.height)
        .min_inner_size(MAIN_MIN_WIDTH, MAIN_MIN_HEIGHT)
        .visible(false)
        .initialization_script("window.__APP_MODE__ = { mode: 'window' };");

    if let (Some(x), Some(y)) = (bounds.x, bounds.y) {
        builder = builder.position(x, y);
    }

    let win = builder.build()?;
    crate::log::write("主窗口 build 完成");
    let handle = app.clone();
    win.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => remember_bounds(&handle, MAIN_LABEL),
        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => save_state(&handle),
        _ => {}
    });
    win.show()?;
    win.set_focus()?;
    crate::log::write("主窗口已显示");
    Ok(())
}

pub fn create_float(app: &AppHandle) -> tauri::Result<()> {
    if app.get_webview_window(FLOAT_LABEL).is_some() {
        return Ok(());
    }
    crate::log::write("create_float 开始（按记忆状态重建）");
    let float = {
        let store = app.state::<StateStore>();
        let state = store
            .0
            .lock()
            .map_err(|_| tauri::Error::Io(std::io::Error::other("窗口状态锁已损坏")))?;
        state.float.clone()
    };

    let opacity = clamp_opacity(float.opacity);
    let script = format!(
        "window.__APP_MODE__ = {{ mode: 'float', opacity: {opacity} }};"
    );

    let mut builder = WebviewWindowBuilder::new(app, FLOAT_LABEL, WebviewUrl::App("index.html".into()))
        .title("大模型余额看板")
        .inner_size(float.width, float.height)
        .min_inner_size(FLOAT_MIN_WIDTH, FLOAT_MIN_HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(true)
        .always_on_top(float.always_on_top)
        .skip_taskbar(true)
        .visible(false)
        .initialization_script(&script);

    if let (Some(x), Some(y)) = (float.x, float.y) {
        builder = builder.position(x, y);
    }

    let win = builder.build()?;
    crate::log::write("悬浮窗 build 完成");
    let handle = app.clone();
    win.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            remember_bounds(&handle, FLOAT_LABEL);
            push_float_state(&handle, matches!(event, WindowEvent::Moved(_)));
        }
        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => save_state(&handle),
        _ => {}
    });
    win.show()?;
    crate::log::write("悬浮窗已显示");
    Ok(())
}

/// 销毁悬浮窗（用完即释放 WebView 进程）
pub fn destroy_float(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(FLOAT_LABEL) {
        crate::log::write("destroy_float：销毁悬浮窗并释放 WebView");
        remember_bounds(app, FLOAT_LABEL);
        let _ = win.destroy();
    } else {
        crate::log::write("destroy_float：悬浮窗不存在，无需销毁");
    }
    save_state(app);
}

/// 切换悬浮窗：存在则销毁，不存在则按记忆状态重建
pub fn toggle_float(app: &AppHandle) -> bool {
    if app.get_webview_window(FLOAT_LABEL).is_some() {
        crate::log::write("toggle_float：悬浮窗存在 → 销毁");
        destroy_float(app);
        return false;
    }
    crate::log::write("toggle_float：悬浮窗不存在 → 重建");
    let _ = create_float(app);
    app.get_webview_window(FLOAT_LABEL).is_some()
}

pub fn show_main(app: &AppHandle) {
    if app.get_webview_window(MAIN_LABEL).is_none() {
        let _ = create_main(app);
        return;
    }
    if let Some(win) = app.get_webview_window(MAIN_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

/// 悬浮窗拖动／缩放状态通知，交给页面显示可操作边界
fn push_float_state(app: &AppHandle, moving: bool) {
    let _ = app.emit(
        "float:state",
        serde_json::json!({ "moving": moving, "resizing": !moving }),
    );
}

// ---------------------------------------------------------------- 悬浮窗参数

pub fn set_float_opacity(app: &AppHandle, value: f64) -> f64 {
    let opacity = clamp_opacity(value);
    if let Some(store) = app.try_state::<StateStore>() {
        if let Ok(mut state) = store.0.lock() {
            state.float.opacity = opacity;
        }
    }
    save_state(app);
    let _ = app.emit("float:opacity", opacity);
    opacity
}

pub fn set_float_always_on_top(app: &AppHandle, value: bool) -> bool {
    if let Some(store) = app.try_state::<StateStore>() {
        if let Ok(mut state) = store.0.lock() {
            state.float.always_on_top = value;
        }
    }
    save_state(app);
    if let Some(win) = app.get_webview_window(FLOAT_LABEL) {
        let _ = win.set_always_on_top(value);
    }
    value
}

// ---------------------------------------------------------------- 广播

pub fn broadcast_filters(app: &AppHandle, filters: Vec<String>) {
    let _ = app.emit("view:filters", filters);
}

// ---------------------------------------------------------------- 快捷键与菜单

pub fn register_shortcuts(app: &AppHandle) {
    let bindings: Vec<(&str, fn(&AppHandle))> = vec![
        ("CommandOrControl+Shift+B", |a| {
            toggle_float(a);
        }),
        ("CommandOrControl+Shift+W", show_main),
    ];

    let mut results = Vec::new();
    for (accelerator, action) in bindings {
        let handle = app.clone();
        let ok = app
            .global_shortcut()
            .on_shortcut(accelerator, move |_app, _shortcut, event| {
                if event.state == ShortcutState::Pressed {
                    action(&handle);
                }
            })
            .is_ok();
        if !ok {
            eprintln!("全局快捷键注册失败：{accelerator}");
        }
        results.push(ShortcutInfo {
            accelerator: accelerator.to_string(),
            ok,
        });
    }

    if let Some(status) = app.try_state::<ShortcutStatus>() {
        if let Ok(mut list) = status.0.lock() {
            *list = results;
        }
    }
}

pub fn build_menu(app: &AppHandle) -> tauri::Result<()> {
    let edit = SubmenuBuilder::new(app, "编辑")
        .item(&PredefinedMenuItem::undo(app, Some("撤销"))?)
        .item(&PredefinedMenuItem::redo(app, Some("重做"))?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, Some("剪切"))?)
        .item(&PredefinedMenuItem::copy(app, Some("复制"))?)
        .item(&PredefinedMenuItem::paste(app, Some("粘贴"))?)
        .item(&PredefinedMenuItem::select_all(app, Some("全选"))?)
        .build()?;

    let show_main_item = tauri::menu::MenuItemBuilder::with_id("show-main", "显示主窗口")
        .accelerator("CommandOrControl+Shift+W")
        .build(app)?;
    let toggle_float_item = tauri::menu::MenuItemBuilder::with_id("toggle-float", "显示／隐藏悬浮窗")
        .accelerator("CommandOrControl+Shift+B")
        .build(app)?;

    let reload_item = tauri::menu::MenuItemBuilder::with_id("reload", "重新加载界面")
        .build(app)?;

    let window_menu = SubmenuBuilder::new(app, "窗口")
        .item(&show_main_item)
        .item(&toggle_float_item)
        .separator()
        .item(&reload_item)
        .separator()
        .item(&PredefinedMenuItem::quit(app, Some("退出"))?)
        .build()?;

    let menu = MenuBuilder::new(app).items(&[&edit, &window_menu]).build()?;
    app.set_menu(menu)?;

    app.on_menu_event(|app, event| match event.id().as_ref() {
        "show-main" => show_main(app),
        "toggle-float" => {
            toggle_float(app);
        }
        "reload" => {
            if let Some(win) = app.get_webview_window(MAIN_LABEL) {
                let _ = win.eval("window.location.reload()");
            }
        }
        _ => {}
    });

    Ok(())
}
