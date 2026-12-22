//! 错误目录与统一错误信封（01 §7；00 §7 v6 清单；10 R3～R4、R11；11 §3）。
//!
//! 目录 = 2.x 的 `ERROR_POLICIES`（`packages/errors/src/index.ts`，HTTP 状态与可重试照抄）
//! 加上 ATM 3 新增的码。每个码都有一个默认的 `fix.kind`（11 §3），具体的 `fix.call` 由服务填。

use serde::Serialize;
use serde_json::{Map, Value};
use std::fmt;

macro_rules! catalog {
    ($($code:ident => $http:literal, $retry:literal, $fix:ident;)+) => {
        /// 全部错误码。
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum ErrorCode { $($code),+ }

        impl ErrorCode {
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$code),+];

            pub const fn as_str(self) -> &'static str {
                match self { $(ErrorCode::$code => stringify!($code)),+ }
            }

            pub const fn http_status(self) -> u16 {
                match self { $(ErrorCode::$code => $http),+ }
            }

            pub const fn retryable(self) -> bool {
                match self { $(ErrorCode::$code => $retry),+ }
            }

            /// 11 §3 的默认出路种类。
            pub const fn fix_kind(self) -> FixKind {
                match self { $(ErrorCode::$code => FixKind::$fix),+ }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text { $(stringify!($code) => Some(ErrorCode::$code),)+ _ => None }
            }
        }
    };
}

// 码 => HTTP, 可重试, 默认 fix。
// Call：改正后的同一调用（或一步前置操作）；Reread：先读；AskUser：转告用户；Wait：稍后重试同一调用；
// None：只用于内部错误与 Agent 碰不到的码。
catalog! {
    // —— 2.x 继承 ——
    KNOWLEDGE_UNAVAILABLE => 503, true, Wait;
    AGENT_DOCS_MISSING => 500, true, None;
    AGENT_GUIDE_MISSING => 500, true, None;
    AGENT_RULE_MODIFIED_REQUIRES_REPAIR => 409, false, AskUser;
    AGENT_RULE_NEEDS_EXPLICIT_UPDATE => 409, false, AskUser;
    AGENT_SKILLS_MISSING => 500, true, None;
    AGENT_SKILL_MISSING => 500, true, None;
    AGENT_SKILL_MODIFIED_REQUIRES_REPAIR => 409, false, AskUser;
    // 10 R11 A3 起不再产生，只为 2.x 兼容说明保留。
    ATOMIC_BEGIN_REQUIRES_EXISTING_PROJECT => 422, false, Call;
    BACKUP_FILE_MISSING => 422, false, AskUser;
    BACKUP_HASH_MISMATCH => 422, false, AskUser;
    BACKUP_INTEGRITY_FAILED => 422, false, AskUser;
    BACKUP_MANIFEST_MISMATCH => 422, false, AskUser;
    BACKUP_MANIFEST_MISSING => 422, false, AskUser;
    BACKUP_NOT_FOUND => 404, false, Reread;
    BACKUP_PROJECT_IDENTITY_MISMATCH => 422, false, AskUser;
    BACKUP_RESTORE_SCOPE_UNSUPPORTED => 422, false, AskUser;
    BLOCKED_REASON_REQUIRED => 422, false, Call;
    CANDIDATE_HASH_MISMATCH => 422, false, Reread;
    CHECKLIST_NOT_FOUND => 404, false, Reread;
    CHECKLIST_TASK_MISMATCH => 409, false, Call;
    CLAIM_OWNER_REQUIRED => 422, false, Call;
    COMPLETION_GATE_FAILED => 409, false, Call;
    CONTINUATION_CONFLICT => 409, false, Reread;
    COUNTER_NOT_FOUND => 404, false, None;
    DEPENDENCY_CYCLE => 409, false, Call;
    DEPENDENCY_NOT_READY => 409, false, Call;
    DEPENDENCY_REF_NOT_FOUND => 404, false, Call;
    DISCOVERED_FROM_REF_NOT_FOUND => 404, false, Call;
    DUPLICATE_TOOL_DEFINITION => 500, false, None;
    EXTERNAL_NAME_MISSING => 500, false, None;
    FORBIDDEN => 403, false, None;
    HIERARCHY_CYCLE => 409, false, Call;
    HIERARCHY_DEPTH => 422, false, Call;
    IDEMPOTENCY_CONFLICT => 409, false, Reread;
    IMMUTABLE_RECORD => 409, false, Call;
    IMPORT_OBJECTIVE_MISSING => 422, false, Call;
    IMPORT_SOURCE_CHANGED => 409, false, Reread;
    INTERNAL_ERROR => 500, true, None;
    INVALID_ARGUMENT => 400, false, Call;
    INVALID_CURSOR => 422, false, Call;
    INVALID_PROJECT_CODE => 422, false, Call;
    INVALID_RESPONSE => 502, true, Wait;
    INVALID_TOOL_DESCRIPTION => 500, false, None;
    INVALID_TRANSITION => 409, false, Call;
    INVALID_WORK_ITEM_KEY => 422, false, Call;
    METHOD_NOT_ALLOWED => 405, false, None;
    MIGRATION_FILE_MISSING => 409, false, None;
    MIGRATION_GAP => 409, false, None;
    MIGRATION_HASH_MISMATCH => 409, false, None;
    MIGRATION_HASH_ORIGIN => 409, false, None;
    MIGRATION_HISTORY_GAP => 409, false, None;
    MIGRATION_NAME_MISMATCH => 409, false, None;
    MIGRATION_PLAN_EMPTY => 409, false, None;
    MILESTONE_OBJECTIVE_MISMATCH => 409, false, Call;
    MILESTONE_NOT_FOUND => 404, false, Call;
    NOT_FOUND => 404, false, Reread;
    OBJECTIVE_NOT_FOUND => 404, false, Call;
    OBJECTIVE_REQUIRED => 422, false, Call;
    OPERATION_ID_INVALID => 422, false, Call;
    OPERATION_NOT_FOUND => 404, false, Call;
    PARENT_REF_NOT_FOUND => 404, false, Call;
    PROGRESS_NOT_FOUND => 404, false, Reread;
    PROJECT_ALREADY_EXISTS => 409, false, Call;
    PROJECT_CODE_CONFLICT => 409, false, Call;
    PROJECT_CODE_EXHAUSTED => 409, false, Call;
    PROJECT_DB_QUICK_CHECK_FAILED => 500, true, AskUser;
    PROJECT_DB_UNAVAILABLE => 503, true, AskUser;
    PROJECT_LIFECYCLE_CONFLICT => 409, false, Reread;
    PROJECT_META_MISSING => 500, false, None;
    PROJECT_NOT_FOUND => 404, false, Call;
    PROJECT_PATH_CONFLICT => 409, false, AskUser;
    PROJECT_REQUIRED => 422, false, Call;
    PROJECT_RESTORE_REQUEST_DECIDED => 409, false, Reread;
    PROJECT_RESTORE_REQUEST_NOT_FOUND => 404, false, Reread;
    PROJECT_UPDATE_DRAFT_NOT_FOUND => 404, false, Reread;
    PROJECT_UPDATE_NOT_FOUND => 404, false, Reread;
    RECORD_NOT_FOUND => 404, false, Call;
    RESULT_TOO_LARGE => 422, false, Call;
    REVIEWER_REQUIRED => 403, false, Call;
    REVIEWER_SESSION_REQUIRED => 422, false, Call;
    REVIEW_ALREADY_SUBMITTED => 409, false, Reread;
    REVIEW_BINDING_MISMATCH => 409, false, Reread;
    REVIEW_CHECKLIST_CLOSED => 409, false, Reread;
    REVIEW_IDENTITY_MISMATCH => 409, false, Call;
    REVIEW_REQUEST_CONFLICT => 409, false, Reread;
    REVIEW_REQUEST_NOT_FOUND => 404, false, Reread;
    REVIEW_REQUEST_REQUIRES_SESSION => 422, false, Call;
    REVIEW_TASK_CLOSED => 409, false, Reread;
    REVIEW_TASK_INVALID => 422, false, Call;
    SAVED_VIEW_NAME_REQUIRED => 422, false, None;
    SESSION_CLOSED => 409, false, Call;
    SESSION_NOT_FOUND => 404, false, Call;
    SESSION_NOT_RETIRED => 409, false, Call;
    SESSION_REQUIRED => 422, false, AddParam;
    SESSION_SUCCESSOR_AGENT_MISMATCH => 409, false, Call;
    SESSION_SUCCESSOR_AMBIGUOUS => 409, false, Call;
    SESSION_SUCCESSOR_IDENTITY_MISMATCH => 409, false, Call;
    SETTING_KEY_INVALID => 422, false, None;
    SQLITE_FTS5_TRIGRAM_REQUIRED => 500, false, None;
    SQLITE_VERSION_UNSAFE => 500, false, None;
    TASK_ALREADY_CLAIMED => 409, false, Call;
    UNAUTHORIZED => 401, false, None;
    USER_AUTHORIZATION_REQUIRED => 403, false, AskUser;
    VALIDATION_ERROR => 422, false, Call;
    VERSION_CONFLICT => 409, true, Call;
    WAITING_FOR_REQUIRED => 422, false, Call;
    WORK_ITEM_NOT_FOUND => 404, false, Call;
    // —— ATM 3 新增（00 §7、10 R1～R4、R11）——
    CLAIM_NOT_OWNED => 409, false, Call;
    PLANNING_TARGET_CLOSED => 409, false, Call;
    REVIEW_SELF_NOT_ALLOWED => 409, false, AskUser;
    WORK_ITEM_TERMINAL => 409, false, Call;
    STORE_BUSY => 503, true, Wait;
    SERVICE_UNAVAILABLE => 503, true, Wait;
    // W8h：已发布的库读不出，桥直接报（服务这时不在）；只有用户从备份恢复之后才能重发。
    DATABASE_DAMAGED => 503, false, AskUser;
    KNOWLEDGE_SLUG_CONFLICT => 409, false, Call;
    OPERATION_UNDONE_BY_RESTORE => 409, false, Reread;
    SCOPE_RESTORED => 409, false, Reread;
    TARGET_CHANGED => 409, false, Call;
    EXPECTED_VERSION_REQUIRED => 422, false, Call;
    // 03 C-03：Phone / System 越权，只在内部出现（程序错误）。
    PRINCIPAL_CAPABILITY_DENIED => 403, false, None;
    // 10 R11 A3：桥也无法确定结果，fix.call 是带完整上下文的原调用。
    RESULT_UNKNOWN => 504, true, Call;
    // ATM-T-1191：atm_end 说 completed，手上却还有在做的任务——直接结束会把它们变成没人管的半成品。
    UNFINISHED_CLAIMS => 409, false, Call;
    // 03 §4.3、§4.4、P-008：宿主方法与手机命令的参数错误。
    NOTIFICATION_MODE_INVALID => 422, false, None;
    MCP_CLIENT_UNSUPPORTED => 422, false, None;
    COMMAND_EXPIRED => 410, false, None;
    // ADR-019 §5.3、规格 §7.1：编号有不止一种含义（对照表里的旧编号写入、项目代码与机器段、`~` 后缀多个候选）。
    KEY_AMBIGUOUS => 409, false, Call;
    // —— 加密密钥库（ADR-020 §7.4；规格 docs/secrets-vault.md §7）——
    // DPAPI 自检失败、keyring 解不开或缺被引用的钥匙：整个密钥库不可用（§3.2）。
    VAULT_UNAVAILABLE => 503, false, AskUser;
    // 以下只由 User 路由返回（§7.2）。
    VAULT_NAME_TAKEN => 409, false, AskUser;
    VAULT_ITEMS_FULL => 409, false, AskUser;
    VAULT_ITEM_TOO_LARGE => 422, false, AskUser;
    // 使用记录写不进去：拒绝显示、复制、导出、运行（§6.12、§6.14）。
    VAULT_AUDIT_UNAVAILABLE => 503, true, Wait;
    // 剪贴板格式设置失败（§6.12）。
    VAULT_CLIPBOARD_UNAVAILABLE => 503, true, Wait;
    // 导出目标在项目路径之内或已存在。
    VAULT_EXPORT_PATH_REFUSED => 422, false, AskUser;
    // 以下 Agent 可见（§7.1）：授权命令与运行。
    SECRET_COMMAND_NOT_GRANTED => 409, false, Call;
    SECRET_COMMAND_INVALID => 409, false, AskUser;
    SECRET_ITEM_MISSING => 409, true, Wait;
    SECRET_RUN_LIMIT => 429, true, Wait;
    SECRET_RUN_NOT_FOUND => 404, false, Reread;
    SECRET_REQUEST_LIMIT => 429, false, AskUser;
    // 写入的文字含已知密钥值（§6.9，写入防线 WI-04）。
    SECRET_VALUE_IN_TEXT => 422, false, Call;
    // 运行时项目没有任何绑定路径。
    PROJECT_PATH_UNBOUND => 409, false, AskUser;
    // ATM-T-1278：同一任务连续两轮 CHANGES_REQUESTED 之后，重提前要先写一次重新评估（review_request 的 note）。
    REVIEW_REEVALUATION_REQUIRED => 409, false, Call;
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    Call,
    Reread,
    AskUser,
    Wait,
    /// R11 A3：缺一个只有调用方知道的参数（例如 session），补上它再调同一个工具。
    AddParam,
    None,
}

/// 11 §3 `committed`：这次写入有没有落库，是判断能不能重试的唯一依据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Committed {
    No,
    Yes,
    Unknown,
}

impl Serialize for Committed {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Committed::No => s.serialize_bool(false),
            Committed::Yes => s.serialize_bool(true),
            Committed::Unknown => s.serialize_str("unknown"),
        }
    }
}

/// 一个可以原样执行的工具调用。`arguments` 必须能通过该工具的 schema（W4 校验）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    Call {
        call: ToolCall,
        why: String,
    },
    Reread {
        call: ToolCall,
        why: String,
    },
    AskUser {
        message: String,
    },
    Wait {
        retry_after_ms: u64,
        call: Option<ToolCall>,
    },
    /// R11 A3（10 §A3「`{kind:"add_param", param:"session"}`」）：补上 `param` 再调 `tool`。
    AddParam {
        tool: String,
        param: String,
        why: String,
    },
    None,
}

impl Fix {
    pub fn kind(&self) -> FixKind {
        match self {
            Fix::Call { .. } => FixKind::Call,
            Fix::Reread { .. } => FixKind::Reread,
            Fix::AskUser { .. } => FixKind::AskUser,
            Fix::Wait { .. } => FixKind::Wait,
            Fix::AddParam { .. } => FixKind::AddParam,
            Fix::None => FixKind::None,
        }
    }

    /// fix 里可以原样执行的调用（call、reread、wait 带的那一个）。
    pub fn call(&self) -> Option<&ToolCall> {
        match self {
            Fix::Call { call, .. } | Fix::Reread { call, .. } => Some(call),
            Fix::Wait { call, .. } => call.as_ref(),
            _ => None,
        }
    }
}

/// INVALID_ARGUMENT 的逐项问题（11 §3）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    pub path: String,
    pub problem: ProblemKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub got: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub did_you_mean: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_by: Option<usize>,
}

impl Problem {
    pub fn new(path: impl Into<String>, problem: ProblemKind) -> Self {
        Problem {
            path: path.into(),
            problem,
            got: None,
            did_you_mean: None,
            allowed: None,
            over_by: None,
        }
    }

    pub fn got(mut self, value: impl Into<Value>) -> Self {
        self.got = Some(value.into());
        self
    }

    pub fn allowed(mut self, value: impl Into<Value>) -> Self {
        self.allowed = Some(value.into());
        self
    }

    pub fn over_by(mut self, n: usize) -> Self {
        self.over_by = Some(n);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    Unknown,
    Missing,
    Enum,
    TooLong,
    TooShort,
    TooMany,
    TooFew,
    Pattern,
    Duplicate,
    Empty,
    Conflict,
    /// 这个参数在这里不起作用（例如 atm_search 不带 op_id 时的 session）：去掉它不改变调用的意思，
    /// 所以只有这类问题时自动更正就是去掉它们的同一调用。
    Unused,
}

/// 领域与服务的错误：码、中文消息、结构化 details。信封其余字段（committed、state、fix）由服务补。
#[derive(Clone, Debug, PartialEq)]
pub struct DomainError {
    pub code: ErrorCode,
    pub message: String,
    pub details: Map<String, Value>,
    /// 报错的服务确知这次请求的提交状态时写在这里（例如 begin 遇到垃圾箱里的项目：恢复请求已经提交，
    /// 再报错）。信封以它为准，不按错误码推断（peer W4 r1 P1-05）。`None` 时由适配层按惯例判定。
    pub committed: Option<Committed>,
    /// 通用码的子码，只给界面（ADR-018 第 3 节第 5 条）：`ui-bridge` 把它写成界面信封的 `error.reason`，
    /// 界面按 `code.reason` 取英文。Agent 信封不带它（[`Envelope::reason`] 不序列化）。
    pub reason: Option<&'static str>,
}

impl DomainError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        DomainError {
            code,
            message: message.into(),
            details: Map::new(),
            committed: None,
            reason: None,
        }
    }

    /// 见 [`DomainError::reason`]。
    pub fn reason(mut self, reason: &'static str) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn detail(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.to_owned(), value.into());
        self
    }

    /// 见 [`DomainError::committed`]。
    pub fn committed(mut self, committed: Committed) -> Self {
        self.committed = Some(committed);
        self
    }

    pub fn invalid_argument(problems: Vec<Problem>) -> Self {
        let message = match problems.first() {
            Some(p) => format!("参数不合法：{}", p.path),
            None => "参数不合法".to_owned(),
        };
        DomainError::new(ErrorCode::INVALID_ARGUMENT, message).detail(
            "problems",
            serde_json::to_value(problems).unwrap_or_default(),
        )
    }
}

impl fmt::Display for DomainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for DomainError {}

/// 11 §3 的统一信封。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Envelope {
    pub ok: bool,
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    pub committed: Committed,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<Value>,
    pub fix: Fix,
    /// INVALID_ARGUMENT 的逐项问题（11 §3 放在信封顶层）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problems: Option<Value>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub details: Map<String, Value>,
    /// 只给界面的子码（见 [`DomainError::reason`]）：不序列化，Agent 拿到的字节不变；`ui-bridge` 单独读它。
    #[serde(skip)]
    pub reason: Option<&'static str>,
}

impl Envelope {
    /// `committed` 是适配层的判定；服务在错误上写明了提交状态时以服务的为准。
    pub fn new(error: DomainError, committed: Committed, state: Option<Value>, fix: Fix) -> Self {
        let mut details = error.details;
        let problems = details.remove("problems");
        // 服务按情形覆盖目录里的 retryable（02 §7：垃圾箱里的项目重试也没用）。
        let retryable = details
            .get("retryable")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| error.code.retryable());
        let committed = error.committed.unwrap_or(committed);
        // 内部错误的子码只进日志（规格 §7.1），Agent 拿到的信封不变（评审 R2-P2-03）。没有子码的也留一行：
        // 不然事后只能从 Agent 的对话里翻出来。说明文字不写——它可能带着任务内容。
        if error.code == ErrorCode::INTERNAL_ERROR {
            crate::diag::emit(&format!(
                "request failed: {} reason={} committed={committed:?}",
                error.code,
                error.reason.unwrap_or("none"),
            ));
        }
        Envelope {
            problems,
            ok: false,
            code: error.code,
            retryable,
            message: error.message,
            committed,
            state,
            fix,
            details,
            reason: error.reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 服务在错误上写明的提交状态与 retryable 覆盖适配层的判定（peer W4 r1 P1-05）。
    #[test]
    fn the_service_s_own_statement_wins_in_the_envelope() {
        let stated = DomainError::new(ErrorCode::PROJECT_DB_UNAVAILABLE, "trashed")
            .detail("retryable", false)
            .committed(Committed::Yes);
        let e = Envelope::new(stated, Committed::No, None, Fix::None);
        assert_eq!((e.committed, e.retryable), (Committed::Yes, false));
        let plain = DomainError::new(ErrorCode::STORE_BUSY, "busy");
        let e = Envelope::new(plain, Committed::No, None, Fix::None);
        assert_eq!(
            (e.committed, e.retryable),
            (Committed::No, ErrorCode::STORE_BUSY.retryable())
        );
    }
}
