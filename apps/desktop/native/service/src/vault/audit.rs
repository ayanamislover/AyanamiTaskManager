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
    fn render(self) -> String {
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
    Ok(())
}
