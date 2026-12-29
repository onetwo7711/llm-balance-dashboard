//! 核心逻辑库：配置、错误模型、HTTP 封装与各厂商余额查询。
//!
//! 与 Tauri 层解耦，便于用 `cargo test` 独立验证。

pub mod config;
pub mod error;
pub mod http;
pub mod providers;
pub mod usage;
