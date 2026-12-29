//! 核心逻辑单元测试：数值解析、错误分类、密钥掩码与配置校验。

use serde_json::{json, Value};

use balance_core::config::{apply_config_patch, is_valid_url, mask_key, provider_ids, public_config};
use balance_core::error::{http_error, ErrorCode};
use balance_core::http::{int_value, normalize_currency, numeric_value, percent_value};

#[test]
fn 百分比解析() {
    assert_eq!(percent_value(Some(&json!("8%"))), Some(8.0));
    assert_eq!(percent_value(Some(&json!("100%"))), Some(100.0));
    assert_eq!(percent_value(Some(&json!(12))), Some(12.0));
    assert_eq!(percent_value(Some(&json!("0%"))), Some(0.0));
    assert_eq!(percent_value(Some(&Value::Null)), None);
    assert_eq!(percent_value(Some(&json!(""))), None);
    assert_eq!(percent_value(Some(&json!("abc"))), None);
    assert_eq!(percent_value(Some(&json!(true))), None);
}

#[test]
fn 数值解析保留原始精度() {
    assert_eq!(numeric_value(Some(&json!("152.35"))), Some("152.35".to_string()));
    assert_eq!(numeric_value(Some(&json!(25))), Some("25".to_string()));
    assert_eq!(numeric_value(Some(&json!("0.00"))), Some("0.00".to_string()));
    assert_eq!(numeric_value(Some(&json!(true))), None);
    assert_eq!(numeric_value(Some(&Value::Null)), None);
    assert_eq!(numeric_value(Some(&json!(""))), None);
    assert_eq!(numeric_value(Some(&json!({}))), None);
}

#[test]
fn 整数解析() {
    assert_eq!(int_value(Some(&json!(1796731215319i64))), Some(1796731215319));
    assert_eq!(int_value(Some(&json!("2"))), Some(2));
    assert_eq!(int_value(Some(&Value::Null)), None);
}

#[test]
fn 币种归一() {
    assert_eq!(normalize_currency(Some("cny"), "CNY"), "CNY");
    assert_eq!(normalize_currency(Some("USD"), "CNY"), "USD");
    assert_eq!(normalize_currency(Some("EUR"), "CNY"), "CNY");
    assert_eq!(normalize_currency(None, "CNY"), "CNY");
}

#[test]
fn 错误分类() {
    assert_eq!(http_error(401, "").code, ErrorCode::InvalidKey);
    assert_eq!(http_error(403, "").code, ErrorCode::InvalidKey);
    assert_eq!(http_error(402, "").code, ErrorCode::Insufficient);
    assert_eq!(http_error(404, "").code, ErrorCode::Endpoint);
    assert_eq!(http_error(429, "").code, ErrorCode::RateLimited);
    assert_eq!(http_error(500, "").code, ErrorCode::ServerError);
    assert_eq!(http_error(418, "teapot").code, ErrorCode::Unknown);
}

#[test]
fn 密钥掩码只留尾号() {
    assert_eq!(mask_key(""), "");
    assert_eq!(mask_key("sk-abcdefgh1234"), "••••1234");
    assert_eq!(mask_key("ab"), "••••ab");
}

#[test]
fn 错误文案共十二类() {
    let codes = [
        ErrorCode::NotConfigured,
        ErrorCode::InvalidKey,
        ErrorCode::Insufficient,
        ErrorCode::RateLimited,
        ErrorCode::ServerError,
        ErrorCode::Endpoint,
        ErrorCode::Timeout,
        ErrorCode::Network,
        ErrorCode::Parse,
        ErrorCode::NoBalance,
        ErrorCode::Config,
        ErrorCode::Unknown,
    ];
    assert_eq!(codes.len(), 12);
    for code in codes {
        let (message, hint) = code.text();
        assert!(!message.is_empty(), "{:?} 缺少提示标题", code);
        assert!(!hint.is_empty(), "{:?} 缺少处置建议", code);
    }
}

#[test]
fn 网址校验() {
    assert!(is_valid_url("https://api.deepseek.com/user/balance"));
    assert!(is_valid_url("http://127.0.0.1:8787"));
    assert!(!is_valid_url("ftp://example.com"));
    assert!(!is_valid_url("不是网址"));
    assert!(!is_valid_url(""));
}

#[test]
fn 厂商注册表为四家() {
    let ids = provider_ids();
    assert_eq!(ids, vec!["glm", "deepseek", "moonshot", "minimax"]);
}

#[test]
fn 配置补丁校验网址与多选() {
    let base = json!({
        "glm": { "apiKey": "", "baseUrl": "https://open.bigmodel.cn", "customEndpoint": "", "currency": "CNY" },
        "deepseek": { "apiKey": "", "endpoint": "https://api.deepseek.com/user/balance" },
        "moonshot": { "apiKey": "", "endpoint": "https://api.moonshot.cn/v1/users/me/balance" },
        "minimax": { "apiKey": "", "endpoint": "https://api.minimax.cn/v1/admin/balance", "quotaEndpoint": "https://api.minimax.cn/backend/account/token_plan/remains_percent" },
        "refreshSeconds": 300,
        "view": { "filters": ["glm", "deepseek", "moonshot", "minimax"] }
    });

    // 合法网址：去除末尾斜杠
    let next = apply_config_patch(&base, &json!({
        "deepseek": { "endpoint": "https://api.deepseek.com/user/balance/" }
    }))
    .expect("应通过校验");
    assert_eq!(
        next["deepseek"]["endpoint"],
        json!("https://api.deepseek.com/user/balance")
    );

    // 非法网址：拒绝
    let err = apply_config_patch(&base, &json!({
        "deepseek": { "endpoint": "ftp://bad" }
    }))
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::Config);

    // 币种取值非法：拒绝
    let err = apply_config_patch(&base, &json!({ "glm": { "currency": "EUR" } })).unwrap_err();
    assert_eq!(err.code, ErrorCode::Config);

    // 多选筛选：去重且按注册表顺序
    let next = apply_config_patch(&base, &json!({
        "view": { "filters": ["minimax", "glm", "minimax"] }
    }))
    .expect("应通过校验");
    assert_eq!(next["view"]["filters"], json!(["glm", "minimax"]));

    // 空筛选：拒绝
    let err = apply_config_patch(&base, &json!({ "view": { "filters": [] } })).unwrap_err();
    assert_eq!(err.code, ErrorCode::Config);

    // 刷新间隔边界
    assert!(apply_config_patch(&base, &json!({ "refreshSeconds": 0 })).is_ok());
    assert!(apply_config_patch(&base, &json!({ "refreshSeconds": 30 })).is_ok());
    assert!(apply_config_patch(&base, &json!({ "refreshSeconds": 86400 })).is_ok());
    assert!(apply_config_patch(&base, &json!({ "refreshSeconds": 10 })).is_err());
    assert!(apply_config_patch(&base, &json!({ "refreshSeconds": 90000 })).is_err());
}

#[test]
fn 下发配置不泄漏明文密钥() {
    let config = json!({
        "glm": { "apiKey": "sk-secret-value-1234", "baseUrl": "https://open.bigmodel.cn", "customEndpoint": "", "currency": "CNY" },
        "deepseek": { "apiKey": "", "endpoint": "https://api.deepseek.com/user/balance" },
        "moonshot": { "apiKey": "", "endpoint": "https://api.moonshot.cn/v1/users/me/balance" },
        "minimax": { "apiKey": "", "endpoint": "https://api.minimax.cn/v1/admin/balance", "quotaEndpoint": "https://api.minimax.cn/backend/account/token_plan/remains_percent" },
        "refreshSeconds": 300,
        "view": { "filters": ["glm"] }
    });

    let public = public_config(&config);
    let text = serde_json::to_string(&public).unwrap();
    assert!(!text.contains("sk-secret-value-1234"), "明文密钥不得下发");
    assert!(text.contains("••••1234"), "应下发掩码尾号");
    assert_eq!(public["providers"]["glm"]["configured"], json!(true));
    assert_eq!(public["providers"]["deepseek"]["configured"], json!(false));
    // MiniMax 应同时暴露余额与额度两个接口字段
    let fields = public["providers"]["minimax"]["fields"].as_array().unwrap();
    let keys: Vec<&str> = fields.iter().filter_map(|f| f["key"].as_str()).collect();
    assert!(keys.contains(&"endpoint"));
    assert!(keys.contains(&"quotaEndpoint"));
}

fn 基础配置() -> Value {
    json!({
        "glm": { "apiKey": "", "baseUrl": "https://open.bigmodel.cn", "customEndpoint": "", "currency": "CNY" },
        "deepseek": { "apiKey": "", "endpoint": "https://api.deepseek.com/user/balance" },
        "moonshot": { "apiKey": "", "endpoint": "https://api.moonshot.cn/v1/users/me/balance" },
        "minimax": { "apiKey": "", "endpoint": "https://api.minimax.cn/v1/admin/balance", "quotaEndpoint": "https://api.minimax.cn/backend/account/token_plan/remains_percent" },
        "refreshSeconds": 300,
        "view": { "filters": ["glm", "deepseek", "moonshot", "minimax"], "showDetail": true }
    })
}

#[test]
fn 下发配置包含控制台网址与详情开关() {
    let public = public_config(&基础配置());
    assert_eq!(
        public["providers"]["glm"]["consoleUrl"],
        json!("https://open.bigmodel.cn/finance/overview")
    );
    assert_eq!(
        public["providers"]["deepseek"]["consoleUrl"],
        json!("https://platform.deepseek.com/usage")
    );
    assert_eq!(
        public["providers"]["moonshot"]["consoleUrl"],
        json!("https://platform.moonshot.cn/console/fee-detail")
    );
    assert_eq!(
        public["providers"]["minimax"]["consoleUrl"],
        json!("https://platform.minimax.cn/console/usage")
    );
    // 详情开关缺省为开启
    assert_eq!(public["view"]["showDetail"], json!(true));
}

#[test]
fn userToken等敏感字段只下发掩码() {
    let mut config = 基础配置();
    config["deepseek"]["userToken"] = json!("eyJhbGciOiJIUzI1NiJ9.secret-value-9876");

    let public = public_config(&config);
    let text = serde_json::to_string(&public).unwrap();
    assert!(!text.contains("secret-value-9876"), "userToken 明文不得下发");
    assert!(text.contains("••••9876"), "应下发掩码尾号");

    // 字段定义里应标记为 password，前端据此用密码框并留空表示不修改
    let fields = public["providers"]["deepseek"]["fields"].as_array().unwrap();
    let token_field = fields
        .iter()
        .find(|f| f["key"] == json!("userToken"))
        .expect("应包含 userToken 字段");
    assert_eq!(token_field["type"], json!("password"));
}

#[test]
fn 详情开关可关闭且不影响筛选() {
    let next = apply_config_patch(&基础配置(), &json!({ "view": { "showDetail": false } }))
        .expect("应通过校验");
    assert_eq!(next["view"]["showDetail"], json!(false));
    // 关闭详情时不应丢失已选的厂商
    assert_eq!(
        next["view"]["filters"],
        json!(["glm", "deepseek", "moonshot", "minimax"])
    );

    // 仅更新筛选时不应把详情开关重置
    let next = apply_config_patch(&基础配置(), &json!({ "view": { "filters": ["glm"] } }))
        .expect("应通过校验");
    assert_eq!(next["view"]["filters"], json!(["glm"]));
    assert_eq!(next["view"]["showDetail"], json!(true));
}
