// 大模型余额看板 · Tauri 入口
// 隐藏 Windows 控制台窗口（仅 Release 生效）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use balance_core::http::build_client;

mod commands;
mod log;
mod windows;

fn main() {
    log::write("==== 应用启动 ====");
    let state = windows::load_state();

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(windows::StateStore(Mutex::new(state)))
        .manage(windows::ShortcutStatus(Mutex::new(Vec::new())))
        .manage(commands::AppState {
            client: build_client(),
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::set_config,
            commands::get_balances,
            commands::float_toggle,
            commands::float_hide,
            commands::float_open_solo,
            commands::float_set_opacity,
            commands::float_set_always_on_top,
            commands::float_get_state,
            commands::window_show_main,
            commands::shortcut_status,
            commands::notify_filters,
            commands::app_retry,
            commands::app_quit,
            commands::open_external,
            commands::get_usage,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            log::write("setup 开始");
            match windows::build_menu(&handle) {
                Ok(()) => log::write("菜单已建立"),
                Err(err) => log::write(&format!("菜单建立失败：{err}")),
            }
            windows::register_shortcuts(&handle);
            log::write("快捷键已注册");
            match windows::create_main(&handle) {
                Ok(()) => log::write("主窗口已创建"),
                Err(err) => log::write(&format!("主窗口创建失败：{err}")),
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("应用启动失败")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                windows::save_state(app);
            }
        });
}
