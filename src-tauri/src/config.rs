//! 配置读写：厂商注册表、默认值、校验与脱敏下发。
//!
//! 配置目录**沿用 Electron 版本的旧名**（API账户余额看板）。Tauri 默认按 identifier
//! 建目录，若改用默认值会读不到既有密钥，因此这里显式固定路径。

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Map, Value};
use url::Url;

use crate::error::{ApiError, ErrorCode};

pub const DEFAULT_REFRESH_SECONDS: i64 = 300;

// ---------------------------------------------------------------- 厂商注册表

pub struct FieldDef {
    pub key: &'static str,
    pub label: &'static str,
    /// "url" | "select" | "text"
    pub field_type: &'static str,
    pub placeholder: Option<&'static str>,
    pub required: bool,
    pub advanced: bool,
    pub options: &'static [(&'static str, &'static str)],
}

pub struct ProviderDef {
    pub id: &'static str,
    pub name: &'static str,
    pub key_hint: &'static str,
    /// 控制台余额查询页面，供一键在浏览器中打开
    pub console_url: &'static str,
    pub fields: &'static [FieldDef],
}

static GLM_FIELDS: &[FieldDef] = &[
    FieldDef {
        key: "currency",
        label: "余额币种",
        field_type: "select",
        placeholder: None,
        required: false,
        advanced: false,
        options: &[("CNY", "CNY·人民币"), ("USD", "USD·美元")],
    },
    FieldDef {
        key: "baseUrl",
        label: "接口基础地址",
        field_type: "url",
        placeholder: Some("https://open.bigmodel.cn"),
        required: true,
        advanced: true,
        options: &[],
    },
    FieldDef {
        key: "customEndpoint",
        label: "自定义余额接口地址",
        field_type: "url",
        placeholder: Some("留空则依次尝试内置接口"),
        required: false,
        advanced: true,
        options: &[],
    },
];

static DEEPSEEK_FIELDS: &[FieldDef] = &[
    FieldDef {
        key: "endpoint",
        label: "余额接口地址",
        field_type: "url",
        placeholder: Some("https://api.deepseek.com/user/balance"),
        required: true,
        advanced: false,
        options: &[],
    },
    FieldDef {
        key: "userToken",
        label: "用量查询userToken",
        field_type: "password",
        placeholder: Some("网页登录态，用于查询用量明细"),
        required: false,
        advanced: true,
        options: &[],
    },
];

static MOONSHOT_FIELDS: &[FieldDef] = &[FieldDef {
    key: "endpoint",
    label: "余额接口地址",
    field_type: "url",
    placeholder: Some("https://api.moonshot.cn/v1/users/me/balance"),
    required: true,
    advanced: false,
    options: &[],
}];

static MINIMAX_FIELDS: &[FieldDef] = &[
    FieldDef {
        key: "endpoint",
        label: "余额接口地址",
        field_type: "url",
        placeholder: Some("https://api.minimax.cn/v1/admin/balance"),
        required: true,
        advanced: false,
        options: &[],
    },
    FieldDef {
        key: "quotaEndpoint",
        label: "套餐额度接口地址",
        field_type: "url",
        placeholder: Some(
            "https://api.minimax.cn/backend/account/token_plan/remains_percent",
        ),
        required: false,
        advanced: true,
        options: &[],
    },
];

/// 新增厂商只需在此登记一条记录
pub static PROVIDERS: &[ProviderDef] = &[
    ProviderDef {
        id: "glm",
        name: "智谱GLM",
        key_hint: "在标准API Key页面创建；Coding Plan套餐密钥不能查询余额。",
        console_url: "https://open.bigmodel.cn/finance/overview",
        fields: GLM_FIELDS,
    },
    ProviderDef {
        id: "deepseek",
        name: "DeepSeek",
        key_hint: "在平台控制台的API Keys页面创建。",
        console_url: "https://platform.deepseek.com/usage",
        fields: DEEPSEEK_FIELDS,
    },
    ProviderDef {
        id: "moonshot",
        name: "Kimi",
        key_hint: "在Kimi开放平台的API Keys页面创建；国内站与国际站密钥互不通用。",
        console_url: "https://platform.moonshot.cn/console/fee-detail",
        fields: MOONSHOT_FIELDS,
    },
    ProviderDef {
        id: "minimax",
        name: "MiniMax",
        key_hint: "订阅Key（M Plan／Token Plan）查套餐额度百分比；Admin Key查按量付费余额金额，程序自动识别。",
        console_url: "https://platform.minimax.cn/console/usage",
        fields: MINIMAX_FIELDS,
    },
];

pub fn provider_def(id: &str) -> Option<&'static ProviderDef> {
    PROVIDERS.iter().find(|p| p.id == id)
}

pub fn provider_ids() -> Vec<String> {
    PROVIDERS.iter().map(|p| p.id.to_string()).collect()
}

pub fn provider_name(id: &str) -> String {
    provider_def(id).map(|p| p.name.to_string()).unwrap_or_else(|| id.to_string())
}

/// 各厂商默认配置
pub fn defaults(id: &str) -> Value {
    match id {
        "glm" => json!({
            "apiKey": "",
            "baseUrl": "https://open.bigmodel.cn",
            "customEndpoint": "",
            "currency": "CNY",
        }),
        "deepseek" => json!({
            "apiKey": "",
            "endpoint": "https://api.deepseek.com/user/balance",
            "userToken": "",
        }),
        "moonshot" => json!({
            "apiKey": "",
            "endpoint": "https://api.moonshot.cn/v1/users/me/balance",
        }),
        "minimax" => json!({
            "apiKey": "",
            "endpoint": "https://api.minimax.cn/v1/admin/balance",
            "quotaEndpoint": "https://api.minimax.cn/backend/account/token_plan/remains_percent",
        }),
        _ => json!({ "apiKey": "" }),
    }
}

// ---------------------------------------------------------------- 路径

/// 配置目录：可用 BALANCE_DATA_DIR 覆盖，默认固定为 Electron 版的旧目录名
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BALANCE_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("API账户余额看板")
}

pub fn config_file() -> PathBuf {
    data_dir().join("config.json")
}

// ---------------------------------------------------------------- 读写

pub fn read_config() -> Value {
    let saved: Value = fs::read_to_string(config_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);

    let mut config = Map::new();
    for def in PROVIDERS {
        let mut merged = defaults(def.id)
            .as_object()
            .cloned()
            .unwrap_or_default();
        if let Some(obj) = saved.get(def.id).and_then(|v| v.as_object()) {
            for (k, v) in obj {
                merged.insert(k.clone(), v.clone());
            }
        }
        config.insert(def.id.to_string(), Value::Object(merged));
    }

    let refresh = saved
        .get("refreshSeconds")
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .map(|n| n as i64)
        .unwrap_or(DEFAULT_REFRESH_SECONDS);
    config.insert("refreshSeconds".to_string(), json!(refresh));

    // 展示范围为多选；兼容旧配置里的单值 view.filter
    let all = provider_ids();
    let saved_view = saved.get("view");
    let picked: Option<Vec<String>> = saved_view
        .and_then(|v| v.get("filters"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .or_else(|| {
            saved_view
                .and_then(|v| v.get("filter"))
                .and_then(|v| v.as_str())
                .map(|s| {
                    if s == "all" {
                        all.clone()
                    } else {
                        vec![s.to_string()]
                    }
                })
        });

    let valid: Vec<String> = all
        .iter()
        .filter(|id| picked.as_ref().map(|p| p.contains(id)).unwrap_or(true))
        .cloned()
        .collect();
    let filters = if valid.is_empty() { all } else { valid };
    // 详细信息开关：缺省开启，兼容旧配置
    let show_detail = saved_view
        .and_then(|v| v.get("showDetail"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    config.insert(
        "view".to_string(),
        json!({ "filters": filters, "showDetail": show_detail }),
    );

    Value::Object(config)
}

pub fn write_config(config: &Value) -> Result<(), ApiError> {
    let dir = data_dir();
    fs::create_dir_all(&dir)
        .map_err(|e| ApiError::new(ErrorCode::Config, format!("无法创建配置目录：{e}")))?;
    set_mode(&dir, 0o700);

    let text = serde_json::to_string_pretty(config)
        .map_err(|e| ApiError::new(ErrorCode::Config, e.to_string()))?;
    let file = config_file();
    fs::write(&file, text)
        .map_err(|e| ApiError::new(ErrorCode::Config, format!("无法写入配置：{e}")))?;
    set_mode(&file, 0o600);
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &std::path::Path, _mode: u32) {}

// ---------------------------------------------------------------- 脱敏下发

pub fn mask_key(key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    let tail: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("••••{tail}")
}

fn fields_json(def: &ProviderDef) -> Value {
    Value::Array(
        def.fields
            .iter()
            .map(|f| {
                json!({
                    "key": f.key,
                    "label": f.label,
                    "type": f.field_type,
                    "placeholder": f.placeholder,
                    "required": f.required,
                    "advanced": f.advanced,
                    "options": f.options.iter().map(|(v, l)| json!([v, l])).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// 下发给页面的配置：只含掩码后的密钥尾号，不含明文
pub fn public_config(config: &Value) -> Value {
    let mut providers = Map::new();
    for def in PROVIDERS {
        let cfg = config.get(def.id);
        let mut values = Map::new();
        for field in def.fields {
            let raw = cfg.and_then(|c| c.get(field.key));
            let value = if field.field_type == "password" {
                // 敏感字段只下发掩码，不回传明文
                match raw.and_then(|v| v.as_str()) {
                    Some(s) if !s.is_empty() => json!(mask_key(s)),
                    _ => json!(""),
                }
            } else {
                raw.cloned().unwrap_or(Value::String(String::new()))
            };
            values.insert(field.key.to_string(), value);
        }
        let api_key = cfg
            .and_then(|c| c.get("apiKey"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        providers.insert(
            def.id.to_string(),
            json!({
                "name": def.name,
                "configured": !api_key.is_empty(),
                "masked": mask_key(api_key),
                "keyHint": def.key_hint,
                "consoleUrl": def.console_url,
                "fields": fields_json(def),
                "values": Value::Object(values),
            }),
        );
    }

    let filters = config
        .get("view")
        .and_then(|v| v.get("filters"))
        .cloned()
        .unwrap_or_else(|| json!(provider_ids()));

    let show_detail = config
        .get("view")
        .and_then(|v| v.get("showDetail"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    json!({
        "providers": Value::Object(providers),
        "refreshSeconds": config.get("refreshSeconds").cloned().unwrap_or(json!(DEFAULT_REFRESH_SECONDS)),
        "view": { "filters": filters, "showDetail": show_detail },
        // Tauri 版不再起本地 HTTP 服务，保留字段以兼容前端结构
        "server": { "host": "", "port": 0, "lanAddresses": [] },
    })
}

// ---------------------------------------------------------------- 校验合并

pub fn is_valid_url(value: &str) -> bool {
    match Url::parse(value) {
        Ok(u) => u.scheme() == "http" || u.scheme() == "https",
        Err(_) => false,
    }
}

fn value_to_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

pub fn apply_config_patch(config: &Value, patch: &Value) -> Result<Value, ApiError> {
    let mut next = config.clone();

    for def in PROVIDERS {
        let Some(part) = patch.get(def.id).and_then(|v| v.as_object()) else {
            continue;
        };
        let Some(target) = next.get_mut(def.id).and_then(|v| v.as_object_mut()) else {
            continue;
        };

        // 留空表示不修改
        if let Some(v) = part.get("apiKey") {
            if !v.is_null() {
                target.insert(
                    "apiKey".to_string(),
                    json!(value_to_text(v).trim().to_string()),
                );
            }
        }

        for field in def.fields {
            let Some(v) = part.get(field.key) else {
                continue;
            };
            let text = value_to_text(v).trim().to_string();
            match field.field_type {
                "url" => {
                    if text.is_empty() {
                        if field.required {
                            return Err(ApiError::new(
                                ErrorCode::Config,
                                format!("{}的{}不是合法的http或https地址", def.name, field.label),
                            ));
                        }
                        target.insert(
                            field.key.to_string(),
                            defaults(def.id)
                                .get(field.key)
                                .cloned()
                                .unwrap_or(Value::String(String::new())),
                        );
                    } else {
                        if !is_valid_url(&text) {
                            return Err(ApiError::new(
                                ErrorCode::Config,
                                format!("{}的{}不是合法的http或https地址", def.name, field.label),
                            ));
                        }
                        let cleaned = text.trim_end_matches('/').to_string();
                        target.insert(field.key.to_string(), json!(cleaned));
                    }
                }
                "select" => {
                    if !field.options.iter().any(|(val, _)| *val == text) {
                        return Err(ApiError::new(
                            ErrorCode::Config,
                            format!("{}的{}取值不合法", def.name, field.label),
                        ));
                    }
                    target.insert(field.key.to_string(), json!(text));
                }
                _ => {
                    target.insert(field.key.to_string(), json!(text));
                }
            }
        }
    }

    if let Some(view_patch) = patch.get("view").and_then(|v| v.as_object()) {
        let mut view = next
            .get("view")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();

        if let Some(filters) = view_patch.get("filters") {
            let list: Vec<String> = filters
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let valid: Vec<String> = provider_ids()
                .into_iter()
                .filter(|id| list.contains(id))
                .collect();
            if valid.is_empty() {
                return Err(ApiError::new(ErrorCode::Config, "至少需要选择一个厂商"));
            }
            view.insert("filters".to_string(), json!(valid));
        }

        if let Some(show) = view_patch.get("showDetail") {
            view.insert(
                "showDetail".to_string(),
                json!(show.as_bool().unwrap_or(true)),
            );
        }

        if let Some(obj) = next.as_object_mut() {
            obj.insert("view".to_string(), Value::Object(view));
        }
    }

    if let Some(v) = patch.get("refreshSeconds") {
        let seconds = v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| n as i64)
            .unwrap_or(-1);
        let is_integer = v.as_f64().map(|n| n.fract() == 0.0).unwrap_or(false);
        let in_range = seconds == 0 || (30..=86400).contains(&seconds);
        if !is_integer || !in_range {
            return Err(ApiError::new(
                ErrorCode::Config,
                "自动刷新间隔需为0（关闭）或30~86400之间的整数秒",
            ));
        }
        if let Some(obj) = next.as_object_mut() {
            obj.insert("refreshSeconds".to_string(), json!(seconds));
        }
    }

    Ok(next)
}

/// 取出某厂商的字符串配置项
pub fn cfg_str(config: &Value, id: &str, key: &str) -> Option<String> {
    config
        .get(id)
        .and_then(|c| c.get(key))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}
