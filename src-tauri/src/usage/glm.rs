//! 智谱 GLM 用量：官方接口，普通 API Key 即可。
//!
//! 鉴权头直接放 API Key，**不能加 Bearer 前缀**（加了就鉴权失败）。
//! 时间参数必须是 `yyyy-MM-dd HH:mm:ss`，并带 `timeZone`。

use serde_json::Value;

use super::{encode_time, time_range, ModelUsage, UsagePoint, UsageResult, UsageSummary};
use crate::error::{ApiError, ErrorCode};
use crate::http::{numeric_value, request_json};

const DEFAULT_BASE: &str = "https://open.bigmodel.cn";

fn num(value: Option<&Value>) -> i64 {
    numeric_value(value)
        .and_then(|s| s.parse::<f64>().ok())
        .map(|n| n as i64)
        .unwrap_or(0)
}

fn text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// 取 data 里的业务错误
fn business_error(resp: &crate::http::HttpResponse) -> Option<ApiError> {
    let data = resp.data.as_ref()?;
    let code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(200);
    if code == 200 {
        return None;
    }
    let msg = data
        .get("msg")
        .and_then(|v| v.as_str())
        .unwrap_or("接口返回异常");
    Some(ApiError::new(ErrorCode::Unknown, format!("{code}：{msg}")))
}

pub async fn query(
    client: &reqwest::Client,
    cfg: &Value,
    range_days: i64,
) -> Result<UsageResult, ApiError> {
    let api_key = cfg.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
    if api_key.is_empty() {
        return Err(ApiError::code_only(ErrorCode::NotConfigured));
    }
    let base = cfg
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BASE)
        .trim_end_matches('/');

    let (start, end) = time_range(range_days);
    let start = encode_time(&start);
    let end = encode_time(&end);

    // 每日活动序列与汇总
    let activity_url = format!(
        "{base}/api/monitor/credit-usage/activity?startTime={start}&endTime={end}&timeZone=Asia/Shanghai"
    );
    let activity = request_json(client, &activity_url, Some(api_key)).await?;
    if !activity.ok {
        return Err(crate::error::http_error(activity.status, &activity.raw));
    }
    if let Some(err) = business_error(&activity) {
        return Err(err);
    }

    // 模型用量与缓存命中率
    let detail_url = format!(
        "{base}/api/monitor/credit-usage/usage-detail?usageType=MODEL&startTime={start}&endTime={end}&timeZone=Asia/Shanghai"
    );
    let detail = request_json(client, &detail_url, Some(api_key)).await?;
    if !detail.ok {
        return Err(crate::error::http_error(detail.status, &detail.raw));
    }
    if let Some(err) = business_error(&detail) {
        return Err(err);
    }

    let activity_data = activity
        .data
        .as_ref()
        .and_then(|d| d.get("data"))
        .cloned()
        .unwrap_or(Value::Null);
    let detail_data = detail
        .data
        .as_ref()
        .and_then(|d| d.get("data"))
        .cloned()
        .unwrap_or(Value::Null);

    let mut summary = UsageSummary::default();
    if let Some(sum) = activity_data.get("summary") {
        summary.total_tokens = num(sum.get("totalTokens"));
        summary.peak_daily_tokens = num(sum.get("peakDailyTokens"));
        summary.current_streak_days = sum.get("currentStreakDays").and_then(|v| v.as_i64());
    }
    if let Some(sum) = detail_data.get("summary") {
        summary.cache_hit_rate = sum
            .get("cacheHitRate")
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        summary.total_credits = sum
            .get("totalCredits")
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        summary.average_daily_credits = sum
            .get("averageDailyCredits")
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
    }

    // 每日趋势
    let mut series = Vec::new();
    if let Some(arr) = activity_data.get("series").and_then(|v| v.as_array()) {
        for item in arr {
            series.push(UsagePoint {
                date: item
                    .get("date")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                tokens: num(item.get("totalTokens")),
                requests: 0,
                credits: text(item.get("totalCredits")),
                cost: None,
            });
        }
    }

    // 按模型汇总
    let mut models = Vec::new();
    if let Some(model_usage) = detail_data.get("modelUsage") {
        if let Some(arr) = model_usage.get("modelSummaryList").and_then(|v| v.as_array()) {
            for item in arr {
                let name = item
                    .get("modelName")
                    .or_else(|| item.get("model"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("未命名模型")
                    .to_string();
                models.push(ModelUsage {
                    model: name,
                    tokens: num(item.get("totalTokens")),
                    requests: num(item.get("totalCallCount").or_else(|| item.get("callCount"))),
                    credits: text(item.get("totalCredits")),
                    cost: None,
                });
            }
        }
    }

    // 汇总里的总请求数：模型明细之和
    if summary.total_requests == 0 {
        summary.total_requests = models.iter().map(|m| m.requests).sum();
    }

    Ok(UsageResult {
        provider: "glm".to_string(),
        source: "智谱积分用量接口".to_string(),
        range_days,
        summary,
        series,
        models,
    })
}
