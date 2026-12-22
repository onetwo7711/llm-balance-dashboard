//! DeepSeek：官方余额接口。

use serde_json::Value;

use super::{BreakdownRow, QueryResult};
use crate::error::{ApiError, ErrorCode};
use crate::http::{ensure_ok, normalize_currency, numeric_value, request_json};

const DEFAULT_ENDPOINT: &str = "https://api.deepseek.com/user/balance";

fn parse_deepseek(data: &Value) -> Result<QueryResult, ApiError> {
    let infos = data
        .get("balance_infos")
        .and_then(|v| v.as_array())
        .filter(|arr| !arr.is_empty());

    let Some(infos) = infos else {
        if data.is_object() && (data.get("error").is_some() || data.get("message").is_some()) {
            let detail = data
                .get("error")
                .or_else(|| data.get("message"))
                .cloned()
                .unwrap_or(Value::Null);
            let text = serde_json::to_string(&detail).unwrap_or_default();
            return Err(ApiError::new(
                ErrorCode::Unknown,
                text.chars().take(200).collect::<String>(),
            ));
        }
        return Err(ApiError::code_only(ErrorCode::NoBalance));
    };

    let primary = &infos[0];
    let balance = numeric_value(primary.get("total_balance")).ok_or_else(|| {
        ApiError::new(ErrorCode::Parse, "total_balance字段缺失或格式异常")
    })?;
    let currency = normalize_currency(primary.get("currency").and_then(|v| v.as_str()), "CNY");

    let mut breakdown = Vec::new();
    for info in infos.iter() {
        let info_currency = info
            .get("currency")
            .and_then(|v| v.as_str())
            .unwrap_or(&currency);
        let prefix = if infos.len() > 1 {
            format!("{info_currency}·")
        } else {
            String::new()
        };
        for (label, key) in [("赠金余额", "granted_balance"), ("充值余额", "topped_up_balance")] {
            if let Some(v) = numeric_value(info.get(key)) {
                breakdown.push(BreakdownRow {
                    label: format!("{prefix}{label}"),
                    value: v,
                });
            }
        }
        if infos.len() > 1 {
            if let Some(total) = numeric_value(info.get("total_balance")) {
                breakdown.push(BreakdownRow {
                    label: format!("{info_currency}·总余额"),
                    value: total,
                });
            }
        }
    }

    // is_available 缺省视为可用
    let available = data
        .get("is_available")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    Ok(QueryResult::balance(
        balance,
        currency,
        breakdown,
        available,
        "官方余额接口",
    ))
}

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
    parse_deepseek(resp.data.as_ref().unwrap_or(&Value::Null))
}
