//! 错误模型：与前端约定的 12 类错误码、提示文案与载荷结构。

use serde::Serialize;

/// 错误分类，与 server.js 的 ERROR_TEXT 一一对应
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    NotConfigured,
    InvalidKey,
    Insufficient,
    RateLimited,
    ServerError,
    Endpoint,
    Timeout,
    Network,
    Parse,
    NoBalance,
    Config,
    Unknown,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::NotConfigured => "NOT_CONFIGURED",
            ErrorCode::InvalidKey => "INVALID_KEY",
            ErrorCode::Insufficient => "INSUFFICIENT",
            ErrorCode::RateLimited => "RATE_LIMITED",
            ErrorCode::ServerError => "SERVER_ERROR",
            ErrorCode::Endpoint => "ENDPOINT",
            ErrorCode::Timeout => "TIMEOUT",
            ErrorCode::Network => "NETWORK",
            ErrorCode::Parse => "PARSE",
            ErrorCode::NoBalance => "NO_BALANCE",
            ErrorCode::Config => "CONFIG",
            ErrorCode::Unknown => "UNKNOWN",
        }
    }

    /// (提示标题, 处置建议)
    pub fn text(self) -> (&'static str, &'static str) {
        match self {
            ErrorCode::NotConfigured => (
                "尚未配置API密钥",
                "请在「设置」中填写对应平台的API密钥后刷新。",
            ),
            ErrorCode::InvalidKey => (
                "API密钥无效或已过期",
                "请检查密钥是否填写完整、是否已被删除，以及密钥所属站点是否与接口地址匹配。",
            ),
            ErrorCode::Insufficient => (
                "账户余额不足",
                "平台拒绝继续提供服务，请充值后再试。",
            ),
            ErrorCode::RateLimited => (
                "请求过于频繁",
                "平台已限流，请稍后重试或在设置中增大自动刷新间隔。",
            ),
            ErrorCode::ServerError => (
                "平台服务暂时不可用",
                "平台接口返回服务端错误，稍后会自动重试。",
            ),
            ErrorCode::Endpoint => (
                "接口地址不存在或已变更",
                "可在「设置」中填写自定义余额接口地址。",
            ),
            ErrorCode::Timeout => (
                "请求超时",
                "网络或平台响应过慢，请检查网络与代理设置，或稍后手动刷新。",
            ),
            ErrorCode::Network => (
                "网络连接失败",
                "无法连接到平台接口，请检查网络、代理或防火墙设置。",
            ),
            ErrorCode::Parse => (
                "接口响应格式无法识别",
                "平台接口可能已变更，可在「设置」中填写自定义余额接口地址。",
            ),
            ErrorCode::NoBalance => (
                "接口未返回余额数据",
                "该密钥类型可能不支持余额查询，请确认密钥权限或改用控制台查看。",
            ),
            ErrorCode::Config => (
                "配置保存失败",
                "请检查填写的接口地址是否为完整的http或https地址。",
            ),
            ErrorCode::Unknown => ("查询失败", "请查看下方详细信息，或稍后重试。"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: ErrorCode,
    pub detail: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub fn code_only(code: ErrorCode) -> Self {
        Self {
            code,
            detail: String::new(),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for ApiError {}

/// 序列化给前端的错误载荷，字段与 server.js 的 errorPayload 保持一致
#[derive(Debug, Clone, Serialize)]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
    pub hint: String,
    pub detail: String,
}

pub fn error_payload(err: &ApiError) -> ErrorPayload {
    let (message, hint) = err.code.text();
    let mut detail = err.detail.clone();
    if detail.chars().count() > 300 {
        detail = detail.chars().take(300).collect();
    }
    ErrorPayload {
        code: err.code.as_str().to_string(),
        message: message.to_string(),
        hint: hint.to_string(),
        detail,
    }
}

/// 按 HTTP 状态码归类错误
pub fn http_error(status: u16, raw: &str) -> ApiError {
    match status {
        401 | 403 => ApiError::new(ErrorCode::InvalidKey, format!("HTTP {status}")),
        402 => ApiError::new(ErrorCode::Insufficient, format!("HTTP {status}")),
        404 => ApiError::new(ErrorCode::Endpoint, format!("HTTP {status}")),
        429 => ApiError::new(ErrorCode::RateLimited, format!("HTTP {status}")),
        s if s >= 500 => ApiError::new(ErrorCode::ServerError, format!("HTTP {s}")),
        _ => {
            let snippet: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            let snippet: String = snippet.chars().take(180).collect();
            let detail = if snippet.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}：{snippet}")
            };
            ApiError::new(ErrorCode::Unknown, detail)
        }
    }
}
