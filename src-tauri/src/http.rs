//! HTTP 客户端封装：统一超时、请求头与错误归类。

use std::time::Duration;

use serde_json::Value;

use crate::error::{http_error, ApiError, ErrorCode};

/// 与 server.js 的 REQUEST_TIMEOUT 保持一致
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

pub struct HttpResponse {
    pub status: u16,
    pub ok: bool,
    pub data: Option<Value>,
    pub raw: String,
}

pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent("balance-dashboard/1.0")
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// 发起 GET 并解析 JSON；网络类失败归类为 TIMEOUT / NETWORK
pub async fn request_json(
    client: &reqwest::Client,
    url: &str,
    auth: Option<&str>,
) -> Result<HttpResponse, ApiError> {
    let mut req = client.get(url).header("Accept", "application/json");
    if let Some(token) = auth {
        req = req.header("Authorization", token);
    }

    let response = req.send().await.map_err(|err| {
        if err.is_timeout() {
            ApiError::new(
                ErrorCode::Timeout,
                format!("等待超过{}秒", REQUEST_TIMEOUT.as_secs()),
            )
        } else {
            ApiError::new(ErrorCode::Network, err.to_string())
        }
    })?;

    let status = response.status().as_u16();
    let ok = response.status().is_success();
    let text = response.text().await.unwrap_or_default();
    let data = serde_json::from_str::<Value>(&text).ok();
    let raw: String = text.chars().take(2000).collect();

    Ok(HttpResponse {
        status,
        ok,
        data,
        raw,
    })
}

/// 状态码非 2xx 时转成 ApiError
pub fn ensure_ok(resp: &HttpResponse) -> Result<(), ApiError> {
    if resp.ok {
        Ok(())
    } else {
        Err(http_error(resp.status, &resp.raw))
    }
}

/// 宽松数值解析：与 server.js 的 numericValue 行为一致，返回原始字符串以保留精度
pub fn numeric_value(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(_)) | Some(Value::Object(_))
        | Some(Value::Array(_)) => None,
        Some(Value::String(s)) => {
            if s.is_empty() {
                return None;
            }
            let n: f64 = s.parse().ok()?;
            if n.is_finite() {
                Some(s.clone())
            } else {
                None
            }
        }
        Some(Value::Number(n)) => Some(n.to_string()),
    }
}

/// 宽松整数解析
pub fn int_value(value: Option<&Value>) -> Option<i64> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(_)) | Some(Value::Object(_))
        | Some(Value::Array(_)) => None,
        Some(Value::String(s)) => {
            if s.is_empty() {
                return None;
            }
            s.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n as i64)
        }
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).map(|v| v as i64),
    }
}

/// 百分比字符串，如 "8%" → 8.0
pub fn percent_value(value: Option<&Value>) -> Option<f64> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(_)) | Some(Value::Object(_))
        | Some(Value::Array(_)) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim().trim_end_matches('%');
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|n| n.is_finite())
        }
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()),
    }
}

/// 币种校验：仅接受 CNY / USD，否则回退
pub fn normalize_currency(raw: Option<&str>, fallback: &str) -> String {
    match raw {
        Some(s) if s.eq_ignore_ascii_case("CNY") => "CNY".to_string(),
        Some(s) if s.eq_ignore_ascii_case("USD") => "USD".to_string(),
        _ => fallback.to_string(),
    }
}
