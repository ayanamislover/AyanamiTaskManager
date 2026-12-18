//! 授权命令（规格 §5.2、§6.10、§6.11；ADR-020 §3.2）：用户保存（同时批准）、修改（同时批准）、撤销、列表；能不能
//! 运行由 §5.2 的八条现算（[`check`]，运行器第 1 步与列表共用）。
//!
//! - 保存时解析程序（宿主当时的 PATH 与 PATHEXT，`.cmd`/`.bat` 固定系统目录下的 `cmd.exe`），运行时不再解析。
//! - `def_digest` 由权限字段算出（§6.10）；检查时从行里的字段**重算**再与 `approved_digest` 比，所以任何不经用户的
//!   改动（迁移、手工改库）都回到 `NEEDS_APPROVAL`。
//! - 版本号：全部授权共用一个只增的序列（`max(version) + 1`），撤销后的行留着，版本号不复用。

use std::ffi::OsString;

use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use atm_vault::digest::{Binding, Definition};
use atm_vault::limits::{
    ARGV_MAX, BINDINGS_MAX, GRANT_NAME_MAX, PLAIN_ENV_MAX, PLAIN_ENV_VALUE_MAX, TIMEOUT_DEFAULT_S,
    TIMEOUT_MAX_S,
};
use atm_vault::program::{self, Invalid, Lookup};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::allowed::{self, Allowed};
use super::audit::{self, Action};
use super::store_failed;
use crate::project::{dom_read_error, write_error};
use crate::write::Service;

/// 保存授权的输入（§6.10 的字段；`program` 是用户给的名字或路径，保存时解析）。
#[derive(Clone, Debug, Default)]
pub struct GrantInput {
    pub project_id: String,
    pub name: String,
    pub program: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub bindings: Vec<Binding>,
    pub allow_extra_args: bool,
    pub confirm: bool,
    pub session: Option<String>,
    pub expires_at: Option<String>,
    pub timeout_s: Option<u32>,
}

/// 保存的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantSaved {
    pub id: String,
    pub version: i64,
    pub def_digest: String,
}

/// 一条授权（库里的一行）。
#[derive(Clone, Debug)]
pub(crate) struct Grant {
    pub id: String,
    pub def: Definition,
    pub approved_digest: Option<String>,
    pub stored_digest: String,
    pub status: String,
    pub version: i64,
}

impl Grant {
    pub(crate) fn resolved(&self) -> program::Resolved {
        program::Resolved {
            program: self.def.program.clone(),
            interpreter: self.def.interpreter.clone(),
        }
    }
}

pub(crate) fn invalid_command(reason: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::SECRET_COMMAND_INVALID,
        "授权命令的程序、参数或工作目录不合格；请用户在 ATM 里改授权（脚本放到路径不含特殊字符的位置，或改用 .exe）",
        Some(reason),
        Vec::new(),
    )
}

fn bad(field: &'static str) -> DomainError {
    allowed::error(
        ErrorCode::INVALID_ARGUMENT,
        "授权命令的字段不合格",
        Some("GRANT_FIELD"),
        vec![("field", Allowed::word(field))],
    )
}

/// 不能被授权设置或绑定、也不从宿主环境传给子进程的名字（不分大小写）：§6.11 的固定保留名、派单清理清单
/// （同一份，`atm_domain::host_env`），以及 ATM 自己与 Claude 会话的前缀。
pub(crate) fn reserved_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    program::RESERVED_ENV.contains(&upper.as_str()) || stripped_env(&upper)
}

/// 从宿主环境里去掉的名字（大写比较）：派单的清理清单与前缀（ATM 自己的变量、会把会话串到宿主的 Claude 变量）。
pub(crate) fn stripped_env(upper: &str) -> bool {
    atm_domain::host_env::HOST_SESSION_ENV
        .iter()
        .any(|(n, _)| *n == upper)
        || atm_domain::host_env::STRIPPED_PREFIXES
            .iter()
            .any(|p| upper.starts_with(p))
}

fn grant_name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= GRANT_NAME_MAX
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

/// 程序解析用的宿主环境（保存授权的那一刻）。
pub(crate) struct HostLookup {
    pub path: Option<OsString>,
    pub pathext: Option<OsString>,
    pub system_dir: std::path::PathBuf,
}

/// 校验并组出 `D`（§6.10）。程序在这里解析。
pub(crate) fn definition(input: &GrantInput, host: &HostLookup) -> Result<Definition, DomainError> {
    if !grant_name_ok(&input.name) {
        return Err(bad("name"));
    }
    let resolved = program::resolve(
        &input.program,
        &Lookup {
            path: host.path.as_deref(),
            pathext: host.pathext.as_deref(),
            system_dir: &host.system_dir,
        },
    )
    .map_err(|e: Invalid| invalid_command(e.reason()))?;
    if input.argv.len() > ARGV_MAX || !input.argv.iter().all(|a| program::arg_ok(a)) {
        return Err(bad("argv"));
    }
    if resolved.is_batch()
        && (input.allow_extra_args || !input.argv.iter().all(|a| program::bare_arg_ok(a)))
    {
        return Err(invalid_command("BATCH_ARG"));
    }
    if program::cwd_segments(&input.cwd).is_none() {
        return Err(invalid_command("CWD"));
    }
    if input.env.len() > PLAIN_ENV_MAX
        || input
            .env
            .iter()
            .any(|(_, v)| v.len() > PLAIN_ENV_VALUE_MAX || v.contains('\0'))
    {
        return Err(bad("env"));
    }
    if input.bindings.len() > BINDINGS_MAX
        || input
            .bindings
            .iter()
            .any(|b| !allowed::is_ulid(&b.item) || !matches!(b.as_.as_str(), "env" | "file"))
    {
        return Err(bad("bindings"));
    }
    let mut names: Vec<String> = Vec::new();
    for name in input
        .env
        .iter()
        .map(|(n, _)| n)
        .chain(input.bindings.iter().map(|b| &b.env))
    {
        let upper = name.to_ascii_uppercase();
        if !program::env_name_ok(name) || reserved_env(name) || names.contains(&upper) {
            return Err(bad("env_name"));
        }
        names.push(upper);
    }
    let timeout_s = input.timeout_s.unwrap_or(TIMEOUT_DEFAULT_S);
    if timeout_s == 0 || timeout_s > TIMEOUT_MAX_S {
        return Err(bad("timeout_s"));
    }
    if input
        .expires_at
        .as_deref()
        .is_some_and(|t| Timestamp::parse(t).is_none())
    {
        return Err(bad("expires_at"));
    }
    if input
        .session
        .as_deref()
        .is_some_and(|s| s.is_empty() || s.len() > 128)
    {
        return Err(bad("session"));
    }
    Ok(Definition {
        project: input.project_id.clone(),
        name: input.name.clone(),
        program: resolved.program,
        interpreter: resolved.interpreter,
        argv: input.argv.clone(),
        cwd: input.cwd.clone(),
        env: input.env.clone(),
        bindings: input.bindings.clone(),
        allow_extra_args: input.allow_extra_args,
        confirm: input.confirm,
        session: input.session.clone(),
        expires_at: input.expires_at.clone(),
        timeout_s,
    })
}

const COLUMNS: &str = "id, project_id, name, program, interpreter, argv_json, cwd_rel, allow_extra_args,
     env_json, bindings_json, confirm_each, session_id, expires_at, timeout_s, def_digest, approved_digest,
     status, version";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Grant> {
    let parse = |i: usize, text: String| -> rusqlite::Result<Value> {
        serde_json::from_str(&text).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
        })
    };
    let argv = parse(5, r.get(5)?)?;
    let env = parse(8, r.get(8)?)?;
    let bindings = parse(9, r.get(9)?)?;
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok(Grant {
        id: r.get(0)?,
        def: Definition {
            project: r.get(1)?,
            name: r.get(2)?,
            program: r.get(3)?,
            interpreter: r.get(4)?,
            argv: strings(&argv),
            cwd: r.get(6)?,
            allow_extra_args: r.get::<_, i64>(7)? != 0,
            env: env
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                        .collect()
                })
                .unwrap_or_default(),
            bindings: bindings
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|b| Binding {
                            item: b["item"].as_str().unwrap_or_default().to_owned(),
                            env: b["env"].as_str().unwrap_or_default().to_owned(),
                            as_: b["as"].as_str().unwrap_or_default().to_owned(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            confirm: r.get::<_, i64>(10)? != 0,
            session: r.get(11)?,
            expires_at: r.get(12)?,
            timeout_s: r.get(13)?,
        },
        stored_digest: r.get(14)?,
        approved_digest: r.get(15)?,
        status: r.get(16)?,
        version: r.get(17)?,
    })
}

pub(crate) fn by_name(
    tx: &Transaction<'_>,
    project_id: &str,
    name: &str,
) -> Result<Option<Grant>, DomainError> {
    tx.query_row(
        &format!(
            "SELECT {COLUMNS} FROM vault_grants WHERE project_id = ?1 AND name = ?2 AND status = 'ACTIVE'"
        ),
        params![project_id, name],
        row,
    )
    .optional()
    .map_err(store_failed)
}

pub(crate) fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Grant>, DomainError> {
    tx.query_row(
        &format!("SELECT {COLUMNS} FROM vault_grants WHERE id = ?1"),
        [id],
        row,
    )
    .optional()
    .map_err(store_failed)
}

fn write_row(
    tx: &Transaction<'_>,
    id: &str,
    def: &Definition,
    digest: &str,
    version: i64,
    now: &str,
    insert: bool,
) -> rusqlite::Result<()> {
    let env: serde_json::Map<String, Value> = def
        .env
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let bindings: Vec<Value> = def
        .bindings
        .iter()
        .map(|b| json!({"item": b.item, "env": b.env, "as": b.as_}))
        .collect();
    let argv = serde_json::to_string(&def.argv).expect("strings serialize");
    let env = Value::Object(env).to_string();
    let bindings = Value::Array(bindings).to_string();
    if insert {
        tx.execute(
            "INSERT INTO vault_grants (id, project_id, name, program, interpreter, argv_json, cwd_rel,
                 allow_extra_args, env_json, bindings_json, confirm_each, session_id, expires_at, timeout_s,
                 def_digest, approved_digest, status, from_request, version, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, 'ACTIVE', NULL, ?16,
                     ?17, ?17)",
            params![
                id,
                def.project,
                def.name,
                def.program,
                def.interpreter,
                argv,
                def.cwd,
                i64::from(def.allow_extra_args),
                env,
                bindings,
                i64::from(def.confirm),
                def.session,
                def.expires_at,
                def.timeout_s,
                digest,
                version,
                now
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE vault_grants SET name = ?2, program = ?3, interpreter = ?4, argv_json = ?5, cwd_rel = ?6,
                 allow_extra_args = ?7, env_json = ?8, bindings_json = ?9, confirm_each = ?10, session_id = ?11,
                 expires_at = ?12, timeout_s = ?13, def_digest = ?14, approved_digest = ?14, version = ?15,
                 updated_at = ?16
             WHERE id = ?1",
            params![
                id,
                def.name,
                def.program,
                def.interpreter,
                argv,
                def.cwd,
                i64::from(def.allow_extra_args),
                env,
                bindings,
                i64::from(def.confirm),
                def.session,
                def.expires_at,
                def.timeout_s,
                digest,
                version,
                now
            ],
        )?;
    }
    Ok(())
}

fn next_version(tx: &Transaction<'_>) -> Result<i64, DomainError> {
    tx.query_row(
        "SELECT coalesce(max(version), 0) + 1 FROM vault_grants",
        [],
        |r| r.get(0),
    )
    .map_err(store_failed)
}

fn name_taken() -> DomainError {
    allowed::error(
        ErrorCode::VAULT_NAME_TAKEN,
        "这个项目里已经有同名的授权命令",
        Some("GRANT_NAME_TAKEN"),
        Vec::new(),
    )
}

fn not_found() -> DomainError {
    allowed::error(
        ErrorCode::NOT_FOUND,
        "没有这条授权命令",
        Some("GRANT_NOT_FOUND"),
        Vec::new(),
    )
}

fn version_conflict() -> DomainError {
    allowed::error(
        ErrorCode::VERSION_CONFLICT,
        "授权命令已经被改过，请刷新后再试",
        None,
        Vec::new(),
    )
}

fn project_exists(tx: &Transaction<'_>, project_id: &str) -> Result<bool, DomainError> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |r| r.get(0),
    )
    .map_err(store_failed)
}

/// §5.2 的第一条不满足的原因（`None` = 都满足）。`session`：发起会话（ID 与是否已关闭）。只读。
pub(crate) fn check(
    tx: &Transaction<'_>,
    grant: &Grant,
    session: Option<(&str, bool)>,
    vault_ok: bool,
    now: Timestamp,
) -> Result<Option<&'static str>, DomainError> {
    if grant.status != "ACTIVE" {
        return Ok(Some("REVOKED"));
    }
    if grant.approved_digest.as_deref() != Some(grant.def.def_digest().as_str()) {
        return Ok(Some("NEEDS_APPROVAL"));
    }
    if grant
        .def
        .expires_at
        .as_deref()
        .is_some_and(|t| Timestamp::parse(t).is_none_or(|t| t <= now))
    {
        return Ok(Some("EXPIRED"));
    }
    if let Some(required) = grant.def.session.as_deref()
        && !matches!(session, Some((s, false)) if s == required)
    {
        return Ok(Some("SESSION"));
    }
    for b in &grant.def.bindings {
        let present: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM vault_items WHERE id = ?1)",
                [&b.item],
                |r| r.get(0),
            )
            .map_err(store_failed)?;
        if !present {
            return Ok(Some("MISSING_ITEM"));
        }
    }
    let exists = |p: &str| std::path::Path::new(p).is_file();
    if !exists(&grant.def.program) || grant.def.interpreter.as_deref().is_some_and(|i| !exists(i)) {
        return Ok(Some("INVALID_PROGRAM"));
    }
    if !vault_ok {
        return Ok(Some("VAULT_UNAVAILABLE"));
    }
    let trashed: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1 AND lifecycle = 'TRASHED')",
            [&grant.def.project],
            |r| r.get(0),
        )
        .map_err(store_failed)?;
    if trashed {
        return Ok(Some("PROJECT_TRASHED"));
    }
    Ok(None)
}

/// 第一条不满足的原因对应的错误（§7.1）。`command`：授权命令名（合格的才进 `details`）。
pub(crate) fn refusal(status: &'static str, command: Option<&str>) -> DomainError {
    let named = || {
        command
            .and_then(Allowed::grant_name)
            .map(|c| vec![("command", c)])
            .unwrap_or_default()
    };
    match status {
        "MISSING_ITEM" => allowed::error(
            ErrorCode::SECRET_ITEM_MISSING,
            "授权命令绑定的条目不在了；请用户在 ATM 里重建条目或改授权",
            Some("DELETED"),
            Vec::new(),
        ),
        "INVALID_PROGRAM" => invalid_command("INVALID_PROGRAM"),
        "VAULT_UNAVAILABLE" => super::Unavailable::NotConfigured.error(),
        "PROJECT_TRASHED" => allowed::error(
            ErrorCode::PROJECT_LIFECYCLE_CONFLICT,
            "项目在回收站里，不能运行授权命令",
            Some("PROJECT_TRASHED"),
            Vec::new(),
        ),
        // `NONE` 时 §7.1 的 `fix` 是一次可直接执行的 `atm_secret(op:"request", …)`：属于 Agent 面（WI-05）。
        other => allowed::error(
            ErrorCode::SECRET_COMMAND_NOT_GRANTED,
            "这条授权命令现在不能运行；请用户在 ATM 里处理",
            Some(match other {
                "REVOKED" => "REVOKED",
                "NEEDS_APPROVAL" => "NEEDS_APPROVAL",
                "EXPIRED" => "EXPIRED",
                "SESSION" => "SESSION",
                "PENDING" => "PENDING",
                _ => "NONE",
            }),
            named(),
        ),
    }
}

impl Service {
    fn host_lookup(&self) -> Result<HostLookup, DomainError> {
        let vault = self.vault()?;
        Ok(vault.run_env().lookup())
    }

    /// `POST /grants`：用户保存一条授权，同时批准（`approved_digest = def_digest`）。
    pub fn vault_save_grant(
        &self,
        principal: &Principal,
        input: GrantInput,
    ) -> Result<GrantSaved, DomainError> {
        capability::require(principal, Capability::VaultGrant)?;
        let def = definition(&input, &self.host_lookup()?)?;
        let digest = def.def_digest();
        let now = self.vault_now();
        let who = audit::principal_kind(principal);
        let result = self
            .store()
            .write(move |tx| {
                if !project_exists(tx, &def.project)? {
                    return Err(bad("project"));
                }
                if by_name(tx, &def.project, &def.name)?.is_some() {
                    return Err(name_taken());
                }
                let id = atm_store::events::ulid(tx).map_err(store_failed)?;
                let version = next_version(tx)?;
                write_row(tx, &id, &def, &digest, version, &now, true).map_err(store_failed)?;
                audit::write_with(
                    tx,
                    who,
                    &now,
                    Action::GrantSave,
                    &audit::Extra {
                        grant: Some((&id, &digest)),
                        ..audit::Extra::default()
                    },
                    audit::Outcome::Ok,
                )
                .map_err(store_failed)?;
                Ok(GrantSaved {
                    id,
                    version,
                    def_digest: digest,
                })
            })
            .map_err(write_error);
        self.vault_refusal_audit(principal, Action::GrantSave, None, result)
    }

    /// `PATCH /grants/:id`：改定义，同时批准。名字也是权限字段（§6.10）。
    pub fn vault_update_grant(
        &self,
        principal: &Principal,
        id: &str,
        version: i64,
        input: GrantInput,
    ) -> Result<GrantSaved, DomainError> {
        capability::require(principal, Capability::VaultGrant)?;
        let def = definition(&input, &self.host_lookup()?)?;
        let digest = def.def_digest();
        let now = self.vault_now();
        let who = audit::principal_kind(principal);
        let id = id.to_owned();
        let target = id.clone();
        let result = self
            .store()
            .write(move |tx| {
                let old = by_id(tx, &id)?.ok_or_else(not_found)?;
                if old.status != "ACTIVE" || old.def.project != def.project {
                    return Err(not_found());
                }
                if old.version != version {
                    return Err(version_conflict());
                }
                if def.name != old.def.name && by_name(tx, &def.project, &def.name)?.is_some() {
                    return Err(name_taken());
                }
                let version = next_version(tx)?;
                write_row(tx, &id, &def, &digest, version, &now, false).map_err(store_failed)?;
                audit::write_with(
                    tx,
                    who,
                    &now,
                    Action::GrantSave,
                    &audit::Extra {
                        grant: Some((&id, &digest)),
                        ..audit::Extra::default()
                    },
                    audit::Outcome::Ok,
                )
                .map_err(store_failed)?;
                Ok(GrantSaved {
                    id,
                    version,
                    def_digest: digest,
                })
            })
            .map_err(write_error);
        self.vault_refusal_audit(principal, Action::GrantSave, Some(&target), result)
    }

    /// `POST /grants/:id/revoke`。
    pub fn vault_revoke_grant(
        &self,
        principal: &Principal,
        id: &str,
        version: i64,
    ) -> Result<(), DomainError> {
        capability::require(principal, Capability::VaultGrant)?;
        self.vault()?;
        let now = self.vault_now();
        let who = audit::principal_kind(principal);
        let id = id.to_owned();
        let target = id.clone();
        let result = self
            .store()
            .write(move |tx| {
                let old = by_id(tx, &id)?.ok_or_else(not_found)?;
                if old.status != "ACTIVE" {
                    return Err(not_found());
                }
                if old.version != version {
                    return Err(version_conflict());
                }
                let next = next_version(tx)?;
                tx.execute(
                    "UPDATE vault_grants SET status = 'REVOKED', version = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, next, now],
                )
                .map_err(store_failed)?;
                audit::write_with(
                    tx,
                    who,
                    &now,
                    Action::GrantRevoke,
                    &audit::Extra {
                        grant: Some((&id, &old.stored_digest)),
                        ..audit::Extra::default()
                    },
                    audit::Outcome::Ok,
                )
                .map_err(store_failed)
            })
            .map_err(write_error);
        self.vault_refusal_audit(principal, Action::GrantRevoke, Some(&target), result)
    }

    /// `GET /grants?project`：全部字段、`status`（§5.2 第一条不满足的原因，或 `ACTIVE`）、`version`。
    pub fn vault_list_grants(
        &self,
        principal: &Principal,
        project_id: &str,
    ) -> Result<Vec<Value>, DomainError> {
        capability::require(principal, Capability::VaultRead)?;
        let vault_ok = self.vault().is_ok();
        let now = self.clock();
        let project_id = project_id.to_owned();
        self.store()
            .read(move |tx| {
                let ids: Vec<String> = tx
                    .prepare(
                        "SELECT id FROM vault_grants WHERE project_id = ?1 ORDER BY name, version",
                    )
                    .and_then(|mut st| {
                        st.query_map([&project_id], |r| r.get(0))?
                            .collect::<rusqlite::Result<_>>()
                    })
                    .map_err(store_failed)?;
                let mut out = Vec::new();
                for id in ids {
                    let g = by_id(tx, &id)?.ok_or_else(not_found)?;
                    let status = check(tx, &g, None, vault_ok, now)?
                        .map(|s| if s == "SESSION" { "ACTIVE" } else { s })
                        .unwrap_or("ACTIVE");
                    let mut doc = g.def.document();
                    doc["id"] = json!(g.id);
                    doc["status"] = json!(status);
                    doc["version"] = json!(g.version);
                    doc["defDigest"] = json!(g.stored_digest);
                    out.push(doc);
                }
                Ok(out)
            })
            .map_err(dom_read_error)
    }
}
