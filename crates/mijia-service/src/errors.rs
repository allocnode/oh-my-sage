use mijia_rules::InvalidId;

pub type Result<T> = std::result::Result<T, Error>;

/// Errors contain only safe labels and identifiers. Neither raw hub payloads
/// nor transport errors (which can carry connection details) cross this API.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Identifier(#[from] InvalidId),
    #[error(transparent)]
    Graph(#[from] mijia_rules::model::ModelError),
    #[error(transparent)]
    Revision(#[from] mijia_rules::revision::RevisionError),
    #[error(transparent)]
    Syntax(#[from] mijia_rules::text::Diagnostic),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("invalid input: {0}")]
    Invalid(&'static str),
    #[error("unavailable: {0}")]
    Unavailable(&'static str),
    #[error("not connected")]
    Disconnected,
    #[error("write was not sent: {0}")]
    NotSent(&'static str),
    #[error("gateway connection changed")]
    Replaced,
    #[error("gateway rejected the login; obtain a new code")]
    LoginRejected,
    #[error("gateway rejected {0}")]
    Rejected(&'static str),
    #[error("deadline exceeded: {0}")]
    Timeout(&'static str),
    #[error("invalid gateway response: {0}")]
    Protocol(&'static str),
    #[error("conflict: {0}")]
    Conflict(&'static str),
    #[error("busy: {0}")]
    Busy(&'static str),
    #[error("write not started; review the earlier pending operation: {0}")]
    Blocked(String),
    #[error("partial success for {0}; inspect remaining state")]
    Partial(String),
    #[error("unknown write outcome for {0}; verify the original hub; do not resubmit or clean up")]
    Unknown(String),
    #[error(
        "previous write confirmed: {0}; current request not applied; refresh the affected resources"
    )]
    Reconciled(String),
    #[error("state unavailable: {0}")]
    Storage(&'static str),
}

// Translate only static diagnostics emitted by this service. Dynamic payloads
// (rule names, hub values and node IDs) must never be dictionary keys.
fn diagnostic(key: &'static str) -> &'static str {
    match key {
        "invalid rule file ID" => "规则文件 ID 无效",
        "missing or invalid revision" => "缺少或无法识别规则版本",
        "ambiguous rule file header" => "规则文件头不明确",
        "missing rule ID" | "missing graph ID" => "缺少规则 ID",
        "invalid enable header" => "规则启用状态无效",
        "rule file has no cards" => "规则文件没有卡片",
        "receipt incomplete or for a different rule; verify the hub before retrying" => {
            "回执不完整或规则不匹配，请先核对中枢状态"
        }
        "invalid rule metadata" => "规则信息无效",
        "invalid status receipt" => "状态回执无效",
        "missing rule file" => "规则文件不存在",
        "expected regular UTF-8 rule file under 8 MiB" => "请选择小于 8 MiB 的普通 UTF-8 规则文件",
        "unreadable rule file" => "无法读取规则文件",
        "rule file changed during the request" => "请求期间规则文件已变更",
        "cannot create private file" => "无法创建私有文件",
        "cannot write rule file" => "无法写入规则文件",
        "cannot sync rule file" => "无法同步规则文件",
        "cannot replace rule file" => "无法替换规则文件",
        "cannot create rule file" => "无法创建规则文件",
        "cannot create rules directory" => "无法创建规则目录",
        "cannot inspect local file" => "无法检查本地文件",
        "local rule ID differs from requested ID" | "mismatched graph ID" => "规则 ID 不匹配",
        "local rule body differs from the hub; file retained, review edits before pulling again" => {
            "本地规则与中枢不同，已保留本地文件，请先检查改动"
        }
        "cannot list rules" => "无法列出规则",
        "incomplete or mismatched preview" => "预览不完整或不匹配",
        "incomplete devices" | "missing devices" => "设备清单不完整",
        "Mijia tool" => "米家工具名",
        "tool arguments" => "工具参数",
        "arguments or required baseHash" => "参数无效或缺少 baseHash",
        "HTTP client" => "HTTP 客户端",
        "MCP initialize" => "MCP 初始化",
        "MCP read response" | "incomplete MCP read response" => "MCP 读取回执",
        "missing gateway_url" => "请提供 gateway_url，或在服务配置中设置 GATEWAY_URL",
        "passcode" => "登录码应为六位数字",
        "live gateway disabled; set MIJIA_LIVE_GATEWAY=1 before startup" => {
            "未启用真实中枢，请在启动前设置 MIJIA_LIVE_GATEWAY=1"
        }
        "private Xiaomi credentials unavailable" => "无法读取小米账号授权",
        "configured hub identity" => "中枢身份",
        "cannot verify configured hub identity" => "无法验证已配置的中枢身份",
        "variable type or initial value" => "变量类型或初始值",
        "empty variable name" => "变量名不能为空",
        "variable declaration" => "变量声明",
        "node type" => "节点类型",
        "node ID" => "节点 ID",
        "node configuration" => "节点配置",
        "unsupported card cannot be changed" => "无法修改暂不支持的卡片",
        "create only supports local variables" => "创建规则时只能声明本规则变量",
        "cannot clear a rule" => "无法清空规则",
        "empty rule name" => "规则名称不能为空",
        "graph identity or presence changed" => "规则身份或存在状态已变化",
        "new overlap" => "卡片发生新的重叠",
        "inconsistent variable declaration" => "变量声明不一致",
        "variable type mismatch" => "变量类型不一致",
        "missing graph" => "缺少规则",
        "variable exists" => "变量已存在",
        "variable is referenced" => "变量仍被引用",
        "rule changed during planning" => "准备修改期间规则已变化，请重新读取",
        "rule still present" => "规则仍然存在",
        "variable changed during scan" | "referenced variable changed" => "变量已变化，请重新读取",
        "draft missing or expired" => "草稿不存在或已过期",
        "draft has no nodes" => "草稿没有节点",
        "batch exceeds 25 nodes" => "每批最多 25 个节点",
        "another writer owns the state directory" => "另一个写入进程正在使用状态目录",
        _ => key,
    }
}

impl Error {
    /// Keep the developer-facing Display implementation stable and localize
    /// diagnostics only at the CLI and MCP presentation boundaries.
    pub fn user_message(&self) -> String {
        use crate::language::{Language, current};
        if current() == Language::English {
            return self.to_string();
        }
        match self {
            Self::Validation(value) => format!("校验失败：{value}"),
            Self::Invalid(key) => format!("输入无效：{}", diagnostic(key)),
            Self::Unavailable(key) => format!("当前不可用：{}", diagnostic(key)),
            Self::Disconnected => "未连接中枢".into(),
            Self::NotSent(key) => format!("写入尚未发出：{}", diagnostic(key)),
            Self::Replaced => "中枢连接已切换".into(),
            Self::LoginRejected => "中枢未接受登录，请获取新的登录码".into(),
            Self::Rejected(key) => format!("中枢拒绝请求：{}", diagnostic(key)),
            Self::Timeout(key) => format!("请求超时：{}", diagnostic(key)),
            Self::Protocol(key) => format!("中枢回复无效：{}", diagnostic(key)),
            Self::Conflict(key) => format!("操作冲突：{}", diagnostic(key)),
            Self::Busy(key) => format!("资源正忙：{}", diagnostic(key)),
            Self::Storage(key) => format!("无法访问本地状态：{}", diagnostic(key)),
            Self::Blocked(prior) => format!("本次未写入，请先核对上次未完成的操作：{prior}"),
            Self::Partial(detail) => {
                format!("操作部分完成：{detail}。先通过只读查询核对当前状态，不要重复提交")
            }
            Self::Unknown(prior) => format!(
                "操作结果未知，相关写入已暂停：{prior}。请只读核对原网关，不要重复提交或清理"
            ),
            Self::Reconciled(prior) => {
                format!("回读已确认上次操作：{prior}。本次未写入，请先核对规则和变量")
            }
            _ => self.to_string(),
        }
    }
}
