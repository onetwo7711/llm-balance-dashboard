//! 用量明细查询：与余额接口相互独立，按需调用。
//!
//! 目前仅智谱与 DeepSeek 可获取用量数据：
//! - 智谱：官方接口，普通 API Key 即可（鉴权头不加 Bearer）
//! - DeepSeek：平台私有 Web 接口，需网页登录态 userToken

pub mod deepseek;
pub mod glm;

use serde::Serialize;

use crate::error::ApiError;
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_tokens: i64,
    pub peak_daily_tokens: i64,
    pub total_requests: i64,
    /// 缓存命中率，0~1 之间的小数字符串
    pub cache_hit_rate: Option<String>,
    pub total_credits: Option<String>,
    pub average_daily_credits: Option<String>,
    pub total_cost: Option<String>,
    pub currency: Option<String>,
    /// 连续活跃天数等附加指标
    pub current_streak_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsagePoint {
    pub date: String,
    pub tokens: i64,
    pub requests: i64,
    pub credits: Option<String>,
    pub cost: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub model: String,
    pub tokens: i64,
    pub requests: i64,
    pub credits: Option<String>,
    pub cost: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageResult {
    pub provider: String,
    pub source: String,
    pub range_days: i64,
    pub summary: UsageSummary,
    pub series: Vec<UsagePoint>,
    pub models: Vec<ModelUsage>,
}

pub async fn query_usage(
    client: &reqwest::Client,
    id: &str,
    cfg: &Value,
    range_days: i64,
) -> Result<UsageResult, ApiError> {
    match id {
        "glm" => glm::query(client, cfg, range_days).await,
        "deepseek" => deepseek::query(client, cfg, range_days).await,
        _ => Err(ApiError::new(
            crate::error::ErrorCode::Unknown,
            format!("{id} 暂不支持用量查询"),
        )),
    }
}

/// 生成「近 N 天」的时间范围，格式 yyyy-MM-dd HH:mm:ss
pub fn time_range(days: i64) -> (String, String) {
    let now = chrono::Local::now();
    let start = now - chrono::Duration::days(days.max(1));
    (
        start.format("%Y-%m-%d 00:00:00").to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// URL 编码（仅处理空格，接口参数中的时间含空格）
pub fn encode_time(value: &str) -> String {
    value.replace(' ', "%20")
}
