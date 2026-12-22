//! 诊断日志：写入配置目录下的 tauri.log，便于在 GUI 启动时排查问题。

use std::fs::OpenOptions;
use std::io::Write;

use balance_core::config::data_dir;

pub fn write(msg: &str) {
    let path = data_dir().join("tauri.log");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "[{}] {}",
            chrono::Local::now().format("%H:%M:%S%.3f"),
            msg
        );
    }
}
