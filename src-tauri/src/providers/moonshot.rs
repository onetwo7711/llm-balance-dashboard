//! Kimi（Moonshot）：开放平台余额接口。

use serde_json::Value;

use super::{BreakdownRow, QueryResult};
use crate::error::{ApiError, ErrorCode};
use crate::http::{ensure_ok, numeric_value, request_json};

const DEFAULT_ENDPOINT: &str = "https://api.moonshot.cn/v1/users/me/balance";

pub async fn query(client: &reqwest::Client, cfg: &Value) -> Result<QueryResult, ApiError> {
    let api_key = cfg.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
    if api_key.is_empty() {
        return Err(ApiError::code_only(ErrorCode::NotConfigured));
    }
    let url = cfg
        .get("endpoint")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_ENDPOINT);

    let resp = request_json(client, url, Some(&format!("Bearer {api_key}"))).await?;
    ensure_ok(&resp)?;
    let data = resp.data.clone().unwrap_or(Value::Null);

    if let Some(code) = data.get("code") {
        let numeric = code
            .as_f64()
            .or_else(|| code.as_str().and_then(|s| s.parse::<f64>().ok()));
        if numeric.map(|n| n != 0.0).unwrap_or(false) {
            let msg = data
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let code_text = match code {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let detail = if msg.is_empty() {
                format!("接口返回错误码{code_text}")
            } else {
                format!("接口返回错误码{code_text}：{msg}")
            };
            return Err(ApiError::new(ErrorCode::Unknown, detail));
        }
    }

    let info = data.get("data").cloned().unwrap_or(Value::Null);
    let balance = numeric_value(info.get("available_balance"))
        .ok_or_else(|| ApiError::code_only(ErrorCode::NoBalance))?;

    let mut breakdown = Vec::new();
    for (label, key) in [("现金余额", "cash_balance"), ("代金券余额", "voucher_balance")] {
        if let Some(v) = numeric_value(info.get(key)) {
            breakdown.push(BreakdownRow {
                label: label.to_string(),
                value: v,
            });
        }
    }

    let available = balance.parse::<f64>().map(|n| n > 0.0).unwrap_or(false);
    Ok(QueryResult::balance(
        balance,
        "CNY".to_string(),
        breakdown,
        available,
        "Kimi余额接口",
    ))
}
