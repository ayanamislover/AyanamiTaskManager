//! 使用记录（规格 §6.14，`vault_audit`）。只有允许字段：ID、枚举值、计数、错误码、时间；没有任意字符串的入口。

use atm_domain::principal::{Principal, PrincipalKind};
use rusqlite::{Transaction, params};

/// §6.14 的动作表里第 I 部分的动作（标「II」的保留不用，E8）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ItemCreate,
    ItemUpdate,
    ItemDelete,
    ItemImport,
    ItemExport,
    ItemSaveFile,
    ItemReveal,
    ItemCopy,
    GrantSave,
    GrantRevoke,
    RequestCreate,
    RequestApprove,
    RequestReject,
    RunConfirmAsked,
    RunConfirmed,
    RunDenied,
    RunStart,
    RunEnd,
    LkRotate,
    /// Agent 取用（ATM-D-805）。
    ItemUse,
    ProjectAllow,
    ProjectRevoke,
}

impl Action {
    pub const fn as_str(self) -> &'static str {
        match self {
            Action::ItemCreate => "ITEM_CREATE",
            Action::ItemUpdate => "ITEM_UPDATE",
            Action::ItemDelete => "ITEM_DELETE",
            Action::ItemImport => "ITEM_IMPORT",
            Action::ItemExport => "ITEM_EXPORT",
            Action::ItemSaveFile => "ITEM_SAVE_FILE",
            Action::ItemReveal => "ITEM_REVEAL",
            Action::ItemCopy => "ITEM_COPY",
            Action::GrantSave => "GRANT_SAVE",
            Action::GrantRevoke => "GRANT_REVOKE",
            Action::RequestCreate => "REQUEST_CREATE",
            Action::RequestApprove => "REQUEST_APPROVE",
            Action::RequestReject => "REQUEST_REJECT",
            Action::RunConfirmAsked => "RUN_CONFIRM_ASKED",
            Action::RunConfirmed => "RUN_CONFIRMED",
            Action::RunDenied => "RUN_DENIED",
            Action::RunStart => "RUN_START",
            Action::RunEnd => "RUN_END",
            Action::LkRotate => "LK_ROTATE",
            Action::ItemUse => "ITEM_USE",
            Action::ProjectAllow => "PROJECT_ALLOW",
            Action::ProjectRevoke => "PROJECT_REVOKE",
        }
    }
}

/// `result`：`OK`、`REFUSED:<错误码>` 或 `FAILED:<fail_reason>`（两者都是枚举值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Refused(atm_domain::error::ErrorCode),
    Failed(&'static str),
}

impl Outcome {
    pub(crate) fn render(self) -> String {
        match self {
            Outcome::Ok => "OK".to_owned(),
            Outcome::Refused(code) => format!("REFUSED:{}", code.as_str()),
            Outcome::Failed(reason) => format!("FAILED:{reason}"),
        }
    }
}

/// 一条使用记录。条目只记 ID。
pub struct Entry<'a> {
    pub action: Action,
    pub item_ids: &'a [String],
    pub outcome: Outcome,
}

/// 主体：USER / AGENT / SYSTEM（手机不会走到密钥库）。
pub fn principal_kind(principal: &Principal) -> &'static str {
    match principal.kind() {
        PrincipalKind::Agent => "AGENT",
        PrincipalKind::System => "SYSTEM",
        PrincipalKind::User | PrincipalKind::Phone => "USER",
    }
}

pub fn write(
    tx: &Transaction<'_>,
    principal: &'static str,
    at: &str,
    entry: &Entry<'_>,
) -> rusqlite::Result<()> {
    write_returning_id(tx, principal, at, entry).map(drop)
}

/// 先记录后使用的那些（§6.12）：使用没做成时用 [`settle`] 把这一条改成真实结果。
pub fn settle(tx: &Transaction<'_>, id: &str, outcome: Outcome) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE vault_audit SET result = ?2 WHERE id = ?1",
        params![id, outcome.render()],
    )
    .map(drop)
}

pub fn write_returning_id(
    tx: &Transaction<'_>,
    principal: &'static str,
    at: &str,
    entry: &Entry<'_>,
) -> rusqlite::Result<String> {
    // 允许字段（§6.14）：条目只记 ID。不是 ID 的东西（名字、值、参数……）进不来：整个写入失败，事务回滚。
    if let Some(bad) = entry
        .item_ids
        .iter()
        .position(|i| !super::allowed::is_ulid(i))
    {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "vault_audit.item_ids[{bad}] is not an id"
        )));
    }
    let id = atm_store::events::ulid(tx)?;
    let items = serde_json::to_string(entry.item_ids).expect("a list of ids serializes");
    tx.execute(
        "INSERT INTO vault_audit (id, at, principal, action, item_ids_json, result)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id,
            at,
            principal,
            entry.action.as_str(),
            items,
            entry.outcome.render()
        ],
    )?;
    Ok(id)
}

/// 运行与授权的使用记录多出的允许字段（§6.14）：授权 ID 与摘要、运行 ID、追加参数的**个数**（不是内容）、
/// 发起的 Agent 与会话（ID）。
#[derive(Default)]
pub struct Extra<'a> {
    pub item_ids: &'a [String],
    pub grant: Option<(&'a str, &'a str)>,
    /// 按项目授权（ATM-D-805）的那个项目：它就是授权，ID 记在 `grant_id` 列，没有摘要。不与 `grant` 同时给。
    pub project_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub extra_args: Option<usize>,
    pub agent_id: Option<&'a str>,
    pub session_id: Option<&'a str>,
}

/// 会话与 Agent 的 ID：只认一组保守的 ID 字符（不是任意字符串）。
pub fn is_plain_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 带 [`Extra`] 的使用记录。每个字段都按它的类型核对；不合格（不是 ID、不是摘要）整个写入失败、事务回滚。
pub fn write_with(
    tx: &Transaction<'_>,
    principal: &'static str,
    at: &str,
    action: Action,
    extra: &Extra<'_>,
    outcome: Outcome,
) -> rusqlite::Result<()> {
    write_with_returning_id(tx, principal, at, action, extra, outcome).map(drop)
}

/// 同 [`write_with`]，返回这一条的 ID（先记录后使用的那些用它改结果，[`settle`]）。
pub fn write_with_returning_id(
    tx: &Transaction<'_>,
    principal: &'static str,
    at: &str,
    action: Action,
    extra: &Extra<'_>,
    outcome: Outcome,
) -> rusqlite::Result<String> {
    let refuse = |what: &str| {
        Err(rusqlite::Error::InvalidParameterName(format!(
            "vault_audit.{what} is not allowed"
        )))
    };
    if extra.item_ids.iter().any(|i| !super::allowed::is_ulid(i)) {
        return refuse("item_ids");
    }
    if let Some((g, d)) = extra.grant
        && (!super::allowed::is_ulid(g) || !is_digest(d))
    {
        return refuse("grant");
    }
    if extra
        .project_id
        .is_some_and(|p| !is_plain_id(p) || extra.grant.is_some())
    {
        return refuse("project_id");
    }
    if extra.run_id.is_some_and(|r| !super::allowed::is_ulid(r)) {
        return refuse("run_id");
    }
    if extra.agent_id.is_some_and(|a| !is_plain_id(a))
        || extra.session_id.is_some_and(|s| !is_plain_id(s))
    {
        return refuse("agent");
    }
    let id = atm_store::events::ulid(tx)?;
    let items = serde_json::to_string(extra.item_ids).expect("a list of ids serializes");
    tx.execute(
        "INSERT INTO vault_audit (id, at, principal, agent_id, session_id, action, item_ids_json, grant_id,
                                  grant_digest, run_id, extra_args, result)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            id,
            at,
            principal,
            extra.agent_id,
            extra.session_id,
            action.as_str(),
            items,
            extra.grant.map(|(g, _)| g).or(extra.project_id),
            extra.grant.map(|(_, d)| d),
            extra.run_id,
            extra.extra_args.map(|n| n as i64),
            outcome.render()
        ],
    )?;
    Ok(id)
}
