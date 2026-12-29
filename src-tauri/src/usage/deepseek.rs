//! DeepSeek 用量：平台私有 Web 接口，需网页登录态 userToken。
//!
//! 接口与官方「用量信息」页面同源，但**不是官方公开 API**，随时可能变更。
//! userToken 取自浏览器 localStorage（platform.deepseek.com 下的 userToken.value），
//! 属于登录凭据，仅用于查询自己账号的用量。

use serde_json::{json, Value};

use super::{ModelUsage, UsagePoint, UsageResult, UsageSummary};
use crate::error::{http_error, ApiError, ErrorCode};

const BASE: &str = "https://platform.deepseek.com";

/// 带平台要求的请求头发起请求，并解包业务错误
async fn request(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<Value, ApiError> {
    let response = client
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("x-app-version", "1.0.0")
        .header("Origin", BASE)
        .header("Referer", format!("{BASE}/usage"))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                ApiError::new(ErrorCode::Timeout, "等待超过12秒")
            } else {
                ApiError::new(ErrorCode::Network, err.to_string())
            }
        })?;

    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error(status, &text));
    }

    let data: Value = serde_json::from_str(&text)
        .map_err(|e| ApiError::new(ErrorCode::Parse, format!("响应不是合法JSON：{e}")))?;

    let code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
    if code != 0 {
        let msg = data
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("接口返回异常");
        // 40002 表示缺少或无效的 userToken
        if code == 40002 {
            return Err(ApiError::new(
                ErrorCode::InvalidKey,
                "userToken 缺失或已失效，请在设置中重新粘贴",
            ));
        }
        return Err(ApiError::new(ErrorCode::Unknown, format!("{code}：{msg}")));
    }

    Ok(data)
}

/// 取出 data.biz_data
fn biz_data(data: &Value) -> Value {
    data.get("data")
        .and_then(|d| d.get("biz_data"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn num(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().map(|v| v as i64).unwrap_or(0),
        Some(Value::String(s)) => s.parse::<f64>().map(|v| v as i64).unwrap_or(0),
        _ => 0,
    }
}

/// 时间戳（秒或毫秒）转 GMT+8 日期
fn date_of(ts: i64) -> String {
    let seconds = if ts > 1_000_000_000_000 { ts / 1000 } else { ts };
    match chrono::DateTime::from_timestamp(seconds, 0) {
        Some(dt) => (dt + chrono::Duration::hours(8))
            .format("%Y-%m-%d")
            .to_string(),
        None => String::new(),
    }
}

pub async fn query(
    client: &reqwest::Client,
    cfg: &Value,
    range_days: i64,
) -> Result<UsageResult, ApiError> {
    let token = cfg.get("userToken").and_then(|v| v.as_str()).unwrap_or("");
    if token.is_empty() {
        return Err(ApiError::new(
            ErrorCode::NotConfigured,
            "需在设置中填写网页登录态 userToken 才能查询用量",
        ));
    }

    // GMT+8 秒级时间戳
    let now = chrono::Utc::now().timestamp() + 8 * 3600;
    let start = now - range_days.max(1) * 86400;

    let amount_url =
        format!("{BASE}/api/v0/usage/by_api_key/amount?start={start}&end={now}&tz=28800");
    let cost_url = format!("{BASE}/api/v0/usage/by_api_key/cost?start={start}&end={now}&tz=28800");

    let amount = biz_data(&request(client, &amount_url, token).await?);
    let cost = biz_data(&request(client, &cost_url, token).await?);

    // 按日期与模型聚合
    let mut by_date: std::collections::BTreeMap<String, UsagePoint> = Default::default();
    let mut by_model: std::collections::BTreeMap<String, ModelUsage> = Default::default();
    let mut total_requests = 0i64;
    let mut total_tokens = 0i64;
    let mut cache_hit = 0i64;
    let mut cache_miss = 0i64;

    if let Some(series) = amount.get("series").and_then(|v| v.as_array()) {
        for entry in series {
            let model = entry
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("未命名模型")
                .to_string();
            let Some(buckets) = entry.get("buckets").and_then(|v| v.as_array()) else {
                continue;
            };
            for bucket in buckets {
                let usage = bucket.get("usage").cloned().unwrap_or(Value::Null);
                let requests = num(usage.get("REQUEST"));
                let response_token = num(usage.get("RESPONSE_TOKEN"));
                let hit = num(usage.get("PROMPT_CACHE_HIT_TOKEN"));
                let miss = num(usage.get("PROMPT_CACHE_MISS_TOKEN"));
                // 输出 token 与缓存命中/未命中同属 token 消耗，一并计入总量
                let tokens = response_token + hit + miss;

                total_requests += requests;
                total_tokens += tokens;
                cache_hit += hit;
                cache_miss += miss;

                let date = date_of(num(bucket.get("time")));
                if !date.is_empty() {
                    let point = by_date.entry(date.clone()).or_insert(UsagePoint {
                        date,
                        tokens: 0,
                        requests: 0,
                        credits: None,
                        cost: None,
                    });
                    point.tokens += tokens;
                    point.requests += requests;
                }

                let item = by_model.entry(model.clone()).or_insert(ModelUsage {
                    model: model.clone(),
                    tokens: 0,
                    requests: 0,
                    credits: None,
                    cost: None,
                });
                item.tokens += tokens;
                item.requests += requests;
            }
        }
    }

    // 消费金额：结构可能随平台调整，这里对常见字段做容错解析
    let mut total_cost = 0.0f64;
    let mut currency: Option<String> = None;
    let collect_cost = |bucket: &Value| -> f64 {
        for key in ["cost", "amount", "total_cost", "total_amount"] {
            if let Some(v) = bucket.get(key) {
                if let Some(n) = v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())) {
                    return n;
                }
            }
        }
        0.0
    };

    if let Some(series) = cost.get("series").and_then(|v| v.as_array()) {
        for entry in series {
            let model = entry
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("未命名模型")
                .to_string();
            if let Some(buckets) = entry.get("buckets").and_then(|v| v.as_array()) {
                for bucket in buckets {
                    let value = collect_cost(bucket);
                    if value == 0.0 {
                        continue;
                    }
                    total_cost += value;
                    let date = date_of(num(bucket.get("time")));
                    if !date.is_empty() {
                        if let Some(point) = by_date.get_mut(&date) {
                            let prev = point.cost.as_deref().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            point.cost = Some(format!("{:.4}", prev + value));
                        }
                    }
                    if let Some(item) = by_model.get_mut(&model) {
                        let prev = item.cost.as_deref().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                        item.cost = Some(format!("{:.4}", prev + value));
                    }
                }
            }
            if currency.is_none() {
                currency = entry
                    .get("currency")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
            }
        }
    } else if let Some(buckets) = cost.get("buckets").and_then(|v| v.as_array()) {
        for bucket in buckets {
            let value = collect_cost(bucket);
            total_cost += value;
            let date = date_of(num(bucket.get("time")));
            if !date.is_empty() {
                if let Some(point) = by_date.get_mut(&date) {
                    let prev = point.cost.as_deref().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                    point.cost = Some(format!("{:.4}", prev + value));
                }
            }
        }
    }
    if currency.is_none() {
        currency = cost
            .get("currency")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }

    let peak = by_date.values().map(|p| p.tokens).max().unwrap_or(0);
    let cache_total = cache_hit + cache_miss;
    let cache_hit_rate = if cache_total > 0 {
        Some(format!("{:.4}", cache_hit as f64 / cache_total as f64))
    } else {
        None
    };

    Ok(UsageResult {
        provider: "deepseek".to_string(),
        source: "DeepSeek 用量页面接口（私有）".to_string(),
        range_days,
        summary: UsageSummary {
            total_tokens,
            peak_daily_tokens: peak,
            total_requests,
            cache_hit_rate,
            total_credits: None,
            average_daily_credits: None,
            total_cost: if total_cost > 0.0 {
                Some(format!("{total_cost:.2}"))
            } else {
                None
            },
            currency,
            current_streak_days: None,
        },
        series: by_date.into_values().collect(),
        models: by_model.into_values().collect(),
    })
}

/// 供前端展示的字段说明，避免硬编码在页面里
pub fn describe() -> Value {
    json!({
        "tokenUrl": "https://platform.deepseek.com/usage",
        "howToGetToken": "登录 platform.deepseek.com 后，在浏览器控制台执行 localStorage.getItem('userToken')，取其中的 value 字段",
    })
}
