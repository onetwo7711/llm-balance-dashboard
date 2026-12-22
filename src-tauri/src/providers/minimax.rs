//! MiniMax：订阅 Key 查套餐额度百分比，Admin Key 查按量付费余额金额，自动识别。
//!
//! 先试套餐额度接口，失败再回退 Admin 余额接口；两者都不可用时，
//! 错误提示同时给出两个接口的返回，便于判断密钥类型。

use serde_json::Value;

use super::{BreakdownRow, Quota, QuotaWindow, QueryResult};
use crate::error::{http_error, ApiError, ErrorCode};
use crate::http::{int_value, normalize_currency, numeric_value, percent_value, request_json};

const DEFAULT_BALANCE_ENDPOINT: &str = "https://api.minimax.cn/v1/admin/balance";
const DEFAULT_QUOTA_ENDPOINT: &str =
    "https://api.minimax.cn/backend/account/token_plan/remains_percent";

/// 解析套餐额度：5 小时窗口与周窗口的已用百分比、状态与重置时间
fn parse_quota(data: &Value) -> Result<Option<Quota>, ApiError> {
    if !data.is_object() {
        return Ok(None);
    }
    let base = data.get("base_resp");
    let code = base
        .and_then(|b| b.get("status_code"))
        .map(|v| int_value(Some(v)).unwrap_or(0))
        .unwrap_or(0);
    if code != 0 {
        let msg = base
            .and_then(|b| b.get("status_msg"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let detail = if msg.is_empty() {
            format!("接口返回错误码{code}")
        } else {
            format!("接口返回错误码{code}：{msg}")
        };
        return Err(ApiError::new(ErrorCode::Unknown, detail));
    }

    let Some(item) = data
        .get("model_remains")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|row| row.is_object()))
    else {
        return Ok(None);
    };

    let interval = QuotaWindow {
        used_percent: percent_value(item.get("current_interval_used_percent")),
        total_percent: percent_value(item.get("current_interval_total_percent")),
        status: int_value(item.get("current_interval_status")),
        end_time: int_value(item.get("end_time")),
        remains_time: int_value(item.get("remains_time")),
    };
    let weekly = QuotaWindow {
        used_percent: percent_value(item.get("current_weekly_used_percent")),
        total_percent: percent_value(item.get("current_weekly_total_percent")),
        status: int_value(item.get("current_weekly_status")),
        end_time: int_value(item.get("weekly_end_time")),
        remains_time: int_value(item.get("weekly_remains_time")),
    };

    if interval.used_percent.is_none() && weekly.used_percent.is_none() {
        return Ok(None);
    }

    Ok(Some(Quota {
        pool: item
            .get("model_name")
            .and_then(|v| v.as_str())
            .unwrap_or("general")
            .to_string(),
        interval,
        weekly,
    }))
}

pub async fn query(client: &reqwest::Client, cfg: &Value) -> Result<QueryResult, ApiError> {
    let api_key = cfg.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
    if api_key.is_empty() {
        return Err(ApiError::code_only(ErrorCode::NotConfigured));
    }
    let auth = format!("Bearer {api_key}");

    // 先按订阅 Key 查套餐额度
    let quota_url = cfg
        .get("quotaEndpoint")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_QUOTA_ENDPOINT);

    let quota_failure: String = match request_json(client, quota_url, Some(&auth)).await {
        Ok(resp) => {
            if !resp.ok {
                format!("HTTP {}", resp.status)
            } else {
                match parse_quota(resp.data.as_ref().unwrap_or(&Value::Null)) {
                    Ok(Some(quota)) => {
                        // 状态 2 表示该窗口已用尽
                        let exhausted = [quota.interval.status, quota.weekly.status]
                            .iter()
                            .any(|s| *s == Some(2));
                        return Ok(QueryResult {
                            kind: "quota".to_string(),
                            balance: None,
                            currency: "CNY".to_string(),
                            breakdown: Vec::new(),
                            quota: Some(quota),
                            available: !exhausted,
                            source: "MiniMax 套餐额度接口".to_string(),
                        });
                    }
                    Ok(None) => "接口未返回额度数据".to_string(),
                    Err(err) => err.detail.clone(),
                }
            }
        }
        Err(err) => {
            if err.detail.is_empty() {
                err.code.as_str().to_string()
            } else {
                err.detail.clone()
            }
        }
    };

    // 回退 Admin 余额接口
    let url = cfg
        .get("endpoint")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BALANCE_ENDPOINT);
    let resp = request_json(client, url, Some(&auth)).await?;
    if !resp.ok {
        let err = http_error(resp.status, &resp.raw);
        return Err(ApiError::new(
            err.code,
            format!("{}；套餐额度接口：{}", err.detail, quota_failure),
        ));
    }

    let data = resp.data.clone().unwrap_or(Value::Null);
    if let Some(error) = data.get("error") {
        if !error.is_null() {
            let text = serde_json::to_string(error).unwrap_or_default();
            let text: String = text.chars().take(200).collect();
            return Err(ApiError::new(
                ErrorCode::Unknown,
                format!("{text}；套餐额度接口：{quota_failure}"),
            ));
        }
    }

    let balance = numeric_value(data.get("available_amount")).ok_or_else(|| {
        ApiError::new(
            ErrorCode::NoBalance,
            format!("套餐额度接口：{quota_failure}"),
        )
    })?;

    let mut breakdown = Vec::new();
    for (label, key) in [
        ("现金余额", "cash_balance"),
        ("代金券余额", "voucher_balance"),
        ("透支额度", "overdraft_limit"),
        ("欠款", "owed_amount"),
    ] {
        if let Some(v) = numeric_value(data.get(key)) {
            breakdown.push(BreakdownRow {
                label: label.to_string(),
                value: v,
            });
        }
    }

    let currency = normalize_currency(data.get("currency").and_then(|v| v.as_str()), "CNY");
    let available = balance.parse::<f64>().map(|n| n > 0.0).unwrap_or(false);
    Ok(QueryResult::balance(
        balance,
        currency,
        breakdown,
        available,
        "MiniMax Admin余额接口",
    ))
}
