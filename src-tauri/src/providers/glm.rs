//! 智谱GLM：控制台账户接口，多端点回退 + 裸密钥／JWT 双重鉴权。

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;

use super::{path_value, BreakdownRow, QueryResult};
use crate::error::{ApiError, ErrorCode};
use crate::http::{ensure_ok, normalize_currency, numeric_value, request_json};

/// 内置端点，按顺序回退
const ENDPOINTS: &[(&str, &str)] = &[
    (
        "/api/biz/account/query-customer-account-report",
        "控制台账户报表",
    ),
    ("/api/paas/v4/users/me/balance", "账户余额接口"),
    ("/api/coding/paas/v4/users/me/balance", "套餐账户余额接口"),
];

/// 余额字段的候选路径，按优先级排列
const BALANCE_PATHS: &[&[&str]] = &[
    &["data", "balance"],
    &["data", "balanceInfo", "balance"],
    &["balanceInfo", "balance"],
    &["balance"],
    &["data", "cashBalance"],
    &["data", "remainBalance"],
    &["data", "availableBalance"],
    &["total_balance"],
    &["data", "totalBalance"],
];

/// 新版智谱密钥形如 id.secret，官方要求用 secret 签发 JWT
fn zhipu_jwt(api_key: &str) -> Option<String> {
    let dot = api_key.find('.')?;
    let id = &api_key[..dot];
    let secret = &api_key[dot + 1..];
    if id.is_empty() || secret.is_empty() {
        return None;
    }
    let now = chrono::Utc::now().timestamp_millis();
    let head = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","sign_type":"SIGN"}"#);
    let body_json = json!({
        "api_key": id,
        "exp": now + 3600 * 1000,
        "timestamp": now,
    });
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_string(&body_json).ok()?.as_bytes());
    let unsigned = format!("{head}.{body}");

    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(unsigned.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Some(format!("{unsigned}.{signature}"))
}

fn looks_like_auth_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    for needle in [
        "1000", "1001", "1002", "401", "403", "身份", "认证", "鉴权", "token",
    ] {
        if lower.contains(needle) {
            return true;
        }
    }
    lower.contains("apikey")
        || lower.contains("api key")
        || lower.contains("api-key")
        || lower.contains("api_key")
}

/// 业务错误码判定：code 为 200 或 0 视为成功
fn zhipu_business_error(data: &Value) -> Option<ApiError> {
    if !data.is_object() {
        return None;
    }
    let code = data
        .get("code")
        .or_else(|| data.get("errCode"))
        .or_else(|| data.get("error").and_then(|e| e.get("code")))?;
    if code.is_null() {
        return None;
    }
    let code_num = code
        .as_f64()
        .or_else(|| code.as_str().and_then(|s| s.parse::<f64>().ok()));
    if let Some(n) = code_num {
        if n == 200.0 || n == 0.0 {
            return None;
        }
    }
    let code_text = match code {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    };
    let msg = data
        .get("msg")
        .or_else(|| data.get("message"))
        .or_else(|| data.get("error").and_then(|e| e.get("message")))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let detail = if msg.is_empty() {
        code_text.clone()
    } else {
        format!("{code_text}：{msg}")
    };
    let probe = format!("{code_text} {msg}");
    if looks_like_auth_error(&probe) {
        Some(ApiError::new(ErrorCode::InvalidKey, detail))
    } else {
        Some(ApiError::new(ErrorCode::Unknown, detail))
    }
}

fn pick_balance(data: &Value) -> Option<String> {
    for path in BALANCE_PATHS {
        if let Some(v) = path_value(data, path) {
            if let Some(found) = numeric_value(Some(v)) {
                return Some(found);
            }
        }
    }
    None
}

/// 解析成功返回 Ok(Some)，结构无法识别返回 Ok(None)
fn parse_glm(data: &Value, fallback_currency: &str) -> Result<Option<QueryResult>, ApiError> {
    if !data.is_object() {
        return Ok(None);
    }
    if let Some(err) = zhipu_business_error(data) {
        return Err(err);
    }
    let Some(balance) = pick_balance(data) else {
        return Ok(None);
    };

    let root = data.get("data").filter(|v| v.is_object()).cloned().unwrap_or(Value::Null);
    let info = data
        .get("balanceInfo")
        .cloned()
        .or_else(|| root.get("balanceInfo").cloned())
        .unwrap_or(Value::Null);

    let mut breakdown = Vec::new();
    let mut add = |label: &str, value: Option<&Value>| {
        if let Some(v) = numeric_value(value) {
            breakdown.push(BreakdownRow {
                label: label.to_string(),
                value: v,
            });
        }
    };
    add("充值余额", root.get("rechargeAmount"));
    let give = root
        .get("giveAmount")
        .filter(|v| !v.is_null())
        .or_else(|| info.get("giftBalance"));
    add("赠金余额", give);
    add("代金券余额", info.get("voucherBalance"));
    add("累计消费", root.get("totalSpendAmount"));

    if let Some(packs) = data.get("packageInfo").and_then(|v| v.as_array()) {
        for pack in packs.iter().take(3) {
            let name = pack
                .get("packageName")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名");
            add(&format!("资源包·{name}"), pack.get("remainingPoints"));
        }
    }

    let currency_raw = data
        .get("currency")
        .and_then(|v| v.as_str())
        .or_else(|| root.get("currency").and_then(|v| v.as_str()));
    let currency = normalize_currency(currency_raw, fallback_currency);
    let available = balance.parse::<f64>().map(|n| n > 0.0).unwrap_or(false);

    Ok(Some(QueryResult::balance(
        balance,
        currency,
        breakdown,
        available,
        "",
    )))
}

pub async fn query(client: &reqwest::Client, cfg: &Value) -> Result<QueryResult, ApiError> {
    let api_key = cfg.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
    if api_key.is_empty() {
        return Err(ApiError::code_only(ErrorCode::NotConfigured));
    }

    let base = cfg
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("https://open.bigmodel.cn")
        .trim_end_matches('/')
        .to_string();
    let custom = cfg
        .get("customEndpoint")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let endpoints: Vec<(String, String)> = if custom.is_empty() {
        ENDPOINTS
            .iter()
            .map(|(p, n)| (format!("{base}{p}"), n.to_string()))
            .collect()
    } else {
        vec![(custom.to_string(), "自定义接口".to_string())]
    };

    let mut auth_modes = vec![("raw".to_string(), format!("Bearer {api_key}"))];
    if let Some(jwt) = zhipu_jwt(api_key) {
        auth_modes.push(("jwt".to_string(), format!("Bearer {jwt}")));
    }

    let fallback_currency = cfg
        .get("currency")
        .and_then(|v| v.as_str())
        .unwrap_or("CNY");
    let mut errors: Vec<ApiError> = Vec::new();

    for (url, name) in &endpoints {
        for (mode, header) in &auth_modes {
            let attempt: Result<QueryResult, ApiError> = async {
                let resp = request_json(client, url, Some(header)).await?;
                ensure_ok(&resp)?;
                let data = resp.data.clone().unwrap_or(Value::Null);
                match parse_glm(&data, fallback_currency)? {
                    Some(mut result) => {
                        result.source = if mode == "jwt" {
                            format!("{name}·JWT鉴权")
                        } else {
                            name.clone()
                        };
                        Ok(result)
                    }
                    None => Err(ApiError::new(
                        ErrorCode::Parse,
                        resp.raw.chars().take(220).collect::<String>(),
                    )),
                }
            }
            .await;

            match attempt {
                Ok(result) => return Ok(result),
                Err(err) => {
                    // 裸密钥被拒绝且密钥形如 id.secret 时，再用 JWT 试同一个端点
                    let retry_with_jwt =
                        err.code == ErrorCode::InvalidKey && mode == "raw" && auth_modes.len() > 1;
                    errors.push(err);
                    if retry_with_jwt {
                        continue;
                    }
                    break;
                }
            }
        }
    }

    // 优先返回信息量最大的错误：无效密钥 > 其他明确错误 > 第一个错误
    Err(errors
        .iter()
        .find(|e| e.code == ErrorCode::InvalidKey)
        .cloned()
        .or_else(|| errors.iter().find(|e| e.code != ErrorCode::Endpoint).cloned())
        .or_else(|| errors.first().cloned())
        .unwrap_or_else(|| ApiError::code_only(ErrorCode::Unknown)))
}
