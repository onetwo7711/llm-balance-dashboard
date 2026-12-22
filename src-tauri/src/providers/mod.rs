//! 厂商查询：统一结果结构与调度。
//!
//! 新增厂商只需在 `config::PROVIDERS` 登记一条记录，并在此处接入对应模块。

pub mod deepseek;
pub mod glm;
pub mod minimax;
pub mod moonshot;

use serde::Serialize;
use serde_json::Value;

use crate::error::{ApiError, ErrorCode};

#[derive(Debug, Clone, Serialize)]
pub struct BreakdownRow {
    pub label: String,
    pub value: String,
}

/// 套餐额度窗口：已用百分比、状态与重置时间
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub used_percent: Option<f64>,
    pub total_percent: Option<f64>,
    pub status: Option<i64>,
    pub end_time: Option<i64>,
    pub remains_time: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Quota {
    pub pool: String,
    pub interval: QuotaWindow,
    pub weekly: QuotaWindow,
}

/// 查询结果，字段名与前端约定一致
#[derive(Debug, Clone, Serialize)]
pub struct QueryResult {
    /// "balance" | "quota"
    pub kind: String,
    pub balance: Option<String>,
    pub currency: String,
    pub breakdown: Vec<BreakdownRow>,
    pub quota: Option<Quota>,
    pub available: bool,
    pub source: String,
}

impl QueryResult {
    pub fn balance(
        balance: String,
        currency: String,
        breakdown: Vec<BreakdownRow>,
        available: bool,
        source: &str,
    ) -> Self {
        Self {
            kind: "balance".to_string(),
            balance: Some(balance),
            currency,
            breakdown,
            quota: None,
            available,
            source: source.to_string(),
        }
    }
}

pub async fn query_provider(
    client: &reqwest::Client,
    id: &str,
    cfg: &Value,
) -> Result<QueryResult, ApiError> {
    match id {
        "glm" => glm::query(client, cfg).await,
        "deepseek" => deepseek::query(client, cfg).await,
        "moonshot" => moonshot::query(client, cfg).await,
        "minimax" => minimax::query(client, cfg).await,
        _ => Err(ApiError::new(
            ErrorCode::Unknown,
            format!("未注册的厂商：{id}"),
        )),
    }
}

/// 按路径取值，如 ["data", "balanceInfo", "balance"]
pub fn path_value<'a>(data: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = data;
    for key in path {
        cur = cur.get(key)?;
    }
    Some(cur)
}
