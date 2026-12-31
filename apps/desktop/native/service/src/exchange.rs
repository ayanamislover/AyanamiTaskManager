//! 项目数据交换的服务入口（06 #27、00 C-07 v6、方案 §4、r2 A4）：导出、可导入来源的列表、导入预览与导入。
//!
//! 机制都在存储层（[`atm_store::package`]）；这里加主体与能力检查、来源的解析与错误码。
//!
//! - 导出（`export.create`）只有 User：在 `N\exports` 写文件，不建备份、不修剪（C-07 v6）。
//! - 来源列表与预览（`import.preview`）A+U，只读，不写任何文件：来源只能是 `N\exports` 里的 `.aytproj`
//!   （按文件名点名，不收任意路径）。
//! - 导入（`import.apply`）只有 User：项目包成为新项目。2.x 的包与备份不再支持（ATM-D-806）。

use crate::write::{Service, internal};
use atm_domain::capability::{self, Capability};
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::keys;
use atm_domain::principal::Principal;
use atm_domain::time::Timestamp;
use atm_store::backup::{side_reader, verify_backup};
use atm_store::package::{self, ExportOptions, Format, ImportOptions, ImportSource, PackageError};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const LIST_MAX: usize = 200;

/// 数据交换用到的位置与产品版本（常驻进程给；测试给临时目录）。
#[derive(Clone, Debug)]
pub struct ExchangeConfig {
    /// `N\exports`：导出写在这里，也是可导入的来源之一。
    pub exports: PathBuf,
    /// 写进 manifest 的产品版本。
    pub app_version: String,
}

/// 一个可导入的来源：`N\exports` 里的一个文件名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportFrom {
    pub name: String,
}

/// 来源所在的位置，写在 `source.origin` 里。
const ORIGIN: &str = "EXPORTS";

impl ImportFrom {
    /// `{kind: "PACKAGE", origin: "EXPORTS", name}`。
    pub fn from_json(v: &Value) -> Result<ImportFrom, DomainError> {
        let field = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let bad =
            |m: &str| DomainError::new(ErrorCode::INVALID_ARGUMENT, m).detail("field", "source");
        if field("kind") != Some("PACKAGE") {
            return Err(bad("source.kind 必须是 PACKAGE"));
        }
        if field("origin") != Some(ORIGIN) {
            return Err(bad("source.origin 必须是 EXPORTS"));
        }
        Ok(ImportFrom {
            name: field("name")
                .ok_or_else(|| bad("source.name 不能为空"))?
                .to_owned(),
        })
    }

    fn view(&self) -> Value {
        json!({"kind": "PACKAGE", "origin": ORIGIN, "name": self.name})
    }
}

fn now() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

pub(crate) fn package_error(e: PackageError) -> DomainError {
    match e {
        PackageError::NotFound(m) => DomainError::new(
            ErrorCode::NOT_FOUND,
            format!("找不到要导入或导出的内容：{m}"),
        )
        .reason("EXCHANGE_SOURCE_NOT_FOUND"),
        PackageError::Invalid(m) => DomainError::new(
            ErrorCode::BACKUP_INTEGRITY_FAILED,
            format!("项目包校验失败，没有导入任何内容：{m}"),
        ),
        PackageError::SchemaMismatch(m) => DomainError::new(
            ErrorCode::BACKUP_MANIFEST_MISMATCH,
            format!("项目包来自数据结构不同的版本，不能直接导入：{m}"),
        )
        .detail("reason", "SCHEMA"),
        PackageError::BadCode { code } => DomainError::new(
            ErrorCode::INVALID_ARGUMENT,
            "包里的项目代码不合格（须以大写字母开头，2–12 位大写字母、数字或连字符）：导入时另给一个代码",
        )
        .detail("field", "code")
        .detail("packageCode", code.as_str())
        .reason("PACKAGE_CODE_INVALID"),
        PackageError::ReservedCode { code } => DomainError::new(
            ErrorCode::INVALID_PROJECT_CODE,
            format!("项目代码 {code} 是已同步项目的机器段写法，留给跨设备同步：导入时另给一个代码"),
        )
        .detail("code", code.as_str())
        .reason("RESERVED_FOR_SYNC")
    .detail("reason", "RESERVED_FOR_SYNC"),
        PackageError::CodeTaken { code, suggested } => DomainError::new(
            ErrorCode::PROJECT_CODE_CONFLICT,
            format!("项目代码 {code} 已被占用：换一个代码再导入（例如 {suggested}）"),
        )
        .detail("code", code.as_str())
        .detail("suggestedCode", suggested.as_str()),
        PackageError::From2x => DomainError::new(
            ErrorCode::BACKUP_MANIFEST_MISMATCH,
            format!(
                "这是 2.x 导出的项目包，这个版本不再读它：用 ATM {} 导入，再从那里导出一份",
                atm_store::publication::LAST_CONVERTING_VERSION
            ),
        )
        .reason("PACKAGE_FROM_2X"),
        PackageError::Write(m) if m.contains("Busy") => {
            DomainError::new(ErrorCode::STORE_BUSY, "存储繁忙，稍后重试").detail("committed", false)
        }
        PackageError::Backup(e) => crate::backups::backup_error(e),
        PackageError::LinkedPath(path) => DomainError::new(
            ErrorCode::BACKUP_INTEGRITY_FAILED,
            format!(
                "数据目录里的 {path} 是链接（junction 或符号链接）：为了不碰数据根以外的内容，没有做任何改动"
            ),
        )
        .detail("reason", "LINKED_PATH"),
        other => internal(other.to_string()),
    }
}

fn file_name_ok(name: &str) -> bool {
    !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && name.len() <= 200
        && name.to_ascii_lowercase().ends_with(".aytproj")
}

impl Service {
    /// Only the User may inspect which deleted identities are contained in a verified whole-DB
    /// backup. Agent-facing backup metadata never includes this per-project catalog.
    pub fn backup_deleted_projects(
        &self,
        principal: &Principal,
        backup_id: &str,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::BackupRestoreScope)?;
        let backup = verify_backup(self.store(), &self.backups_dir()?, backup_id)
            .map_err(crate::backups::backup_error)?;
        let side = side_reader(&backup.source_db()).map_err(crate::backups::backup_error)?;
        let rows: Vec<(String, String, String)> = side
            .prepare("SELECT id,code,name FROM projects ORDER BY code LIMIT 201")
            .map_err(|e| internal(e.to_string()))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| internal(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| internal(e.to_string()))?;
        if rows.len() > 200 {
            return Err(DomainError::new(
                ErrorCode::INVALID_ARGUMENT,
                "这份备份有超过 200 个项目，请使用数据修复工具处理",
            )
            .reason("BACKUP_TOO_MANY_PROJECTS"));
        }
        let mut items = Vec::new();
        for (id, code, name) in rows {
            let key = id.clone();
            let present: bool = self
                .store()
                .read(move |tx| {
                    tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                        [&key],
                        |r| r.get(0),
                    )
                })
                .map_err(|e| internal(format!("{e:?}")))?;
            if present {
                continue;
            }
            let suggested = package::code_status(self.store(), &code).map_err(package_error)?;
            // 已经从备份导回过的（导回的项目还在）：标出来，免得用户以为还没导、再导出一份副本。
            let key = id.clone();
            let imported_as: Option<String> = self
                .store()
                .read(move |tx| {
                    tx.query_row(
                        "SELECT p.code FROM global_feed g JOIN projects p ON p.id = g.aggregate_id
                         WHERE g.type = 'project.imported'
                           AND json_valid(g.payload_json)
                           AND json_extract(g.payload_json, '$.sourceProjectId') = ?1
                         ORDER BY g.global_seq DESC LIMIT 1",
                        [&key],
                        |r| r.get(0),
                    )
                    .optional()
                })
                .map_err(|e| internal(format!("{e:?}")))?;
            items.push(json!({
                "id": id, "code": code, "name": name,
                "codeTaken": suggested.is_some(), "suggestedCode": suggested,
                "importedAs": imported_as,
            }));
        }
        Ok(json!({"backupId": backup.id, "projects": items}))
    }

    /// Import one deleted identity from a verified old whole-DB backup as a new project. This is
    /// not scope rollback: it cannot overwrite a project created after the deletion.
    pub fn import_deleted_project_from_backup(
        &self,
        principal: &Principal,
        backup_id: &str,
        source_project_id: &str,
        code: Option<&str>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::BackupRestoreScope)?;
        capability::require(principal, Capability::ImportApply)?;
        let backup = verify_backup(self.store(), &self.backups_dir()?, backup_id)
            .map_err(crate::backups::backup_error)?;
        let key = source_project_id.to_owned();
        let present: bool = self
            .store()
            .read(move |tx| {
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                    [&key],
                    |r| r.get(0),
                )
            })
            .map_err(|e| internal(format!("{e:?}")))?;
        if present {
            return Err(DomainError::new(
                ErrorCode::PROJECT_ALREADY_EXISTS,
                "这个项目身份仍在当前数据库中，不能作为已删除项目导入",
            ));
        }
        let code = code.map(keys::normalize);
        if code
            .as_deref()
            .is_some_and(|c| !crate::project::valid_code(c))
        {
            return Err(DomainError::new(
                ErrorCode::INVALID_ARGUMENT,
                "新项目代码须以大写字母开头，2–12 位大写字母、数字或连字符",
            )
            .reason("PROJECT_CODE_FORMAT"));
        }
        let exchange = self.exchange()?;
        let at = now().to_string();
        project_view(package::import_project(
            self.store(),
            ImportSource::WholeBackupProject {
                backup: &backup,
                project_id: source_project_id,
            },
            &ImportOptions {
                exports_dir: &exchange.exports,
                at: &at,
                code: code.as_deref(),
                source_label: &format!("whole-backup/{backup_id}/{source_project_id}"),
            },
        ))
    }

    /// 数据交换的位置（见 [`ExchangeConfig`]）。没给时导出与导入报内部错误。
    pub fn with_exchange(mut self, config: ExchangeConfig) -> Self {
        self.exchange = Some(config);
        self
    }

    fn exchange(&self) -> Result<&ExchangeConfig, DomainError> {
        self.exchange
            .as_ref()
            .ok_or_else(|| internal("没有配置导出目录"))
    }

    /// 导出一个项目（`export.create`，只有 User）。`format` 是 `aytproj`、`json` 或 `csv`。
    pub fn export_project(
        &self,
        principal: &Principal,
        project: &str,
        format: &str,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::ExportCreate)?;
        let format = Format::parse(format).ok_or_else(|| {
            DomainError::new(
                ErrorCode::INVALID_ARGUMENT,
                "format 必须是 aytproj、json 或 csv",
            )
            .detail("field", "format")
        })?;
        let id = self.project_scope(project)?;
        let x = self.exchange()?;
        let at = now().to_string();
        let out = package::export_project(
            self.store(),
            &id,
            format,
            &ExportOptions {
                exports_dir: &x.exports,
                at: &at,
                app_version: &x.app_version,
            },
        )
        .map_err(package_error)?;
        Ok(json!({
            "format": out.format.as_str(),
            "projectCode": out.project_code,
            "path": out.path.to_string_lossy(),
            "sha256": out.sha256,
            "sizeBytes": out.size_bytes,
            "createdAt": out.created_at,
            "attachments": out.attachments,
        }))
    }

    /// 可导入的来源（`import.preview`）：`N\exports` 里的 `.aytproj`（新的在前）。
    pub fn import_sources(&self, principal: &Principal) -> Result<Value, DomainError> {
        capability::require(principal, Capability::ImportPreview)?;
        let x = self.exchange()?;
        let mut packages = Vec::new();
        if let Ok(it) = std::fs::read_dir(&x.exports) {
            for e in it.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(meta) = e.metadata() else { continue };
                if !meta.is_file() || !file_name_ok(&name) {
                    continue;
                }
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| {
                        Timestamp::from_millis(i64::try_from(d.as_millis()).unwrap_or(0))
                            .to_string()
                    });
                packages.push(json!({
                    "source": {"kind": "PACKAGE", "origin": ORIGIN, "name": name},
                    "name": name,
                    "origin": ORIGIN,
                    "sizeBytes": meta.len(),
                    "modifiedAt": modified,
                }));
            }
        }
        packages.sort_by(|a, b| {
            b["modifiedAt"]
                .as_str()
                .cmp(&a["modifiedAt"].as_str())
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        packages.truncate(LIST_MAX);
        Ok(json!({ "packages": packages }))
    }

    fn resolve_import(&self, from: &ImportFrom) -> Result<PathBuf, DomainError> {
        let name = &from.name;
        if !file_name_ok(name) {
            return Err(DomainError::new(
                ErrorCode::INVALID_ARGUMENT,
                "source.name 必须是导出目录里的一个 .aytproj 文件名",
            )
            .detail("field", "source"));
        }
        let path = self.exchange()?.exports.join(name);
        if !path.is_file() {
            return Err(
                DomainError::new(ErrorCode::NOT_FOUND, format!("导出目录里没有 {name}"))
                    .reason("EXPORT_FILE_MISSING"),
            );
        }
        Ok(path)
    }

    /// 导入预览（`import.preview`）：只读，不写任何文件。
    pub fn preview_import_source(
        &self,
        principal: &Principal,
        from: &ImportFrom,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::ImportPreview)?;
        let path = self.resolve_import(from)?;
        let i = package::inspect_package(&path).map_err(package_error)?;
        let taken = package::code_status(self.store(), &i.project.code).map_err(package_error)?;
        Ok(json!({
            "kind": "PROJECT",
            "formatVersion": i.format_version,
            "project": {"id": i.project.id, "code": i.project.code, "name": i.project.name},
            "createdAt": i.created_at,
            "applicationVersion": i.application_version,
            "schemaVersion": i.schema_version,
            "counts": i.counts,
            "attachments": i.attachments.len(),
            "attachmentsBytes": i.attachments.iter().map(|f| f.size).sum::<u64>(),
            "codeTaken": taken.is_some(),
            "suggestedCode": taken,
            "sha256": i.sha256,
            "sizeBytes": i.size_bytes,
            "source": from.view(),
        }))
    }

    /// 导入（`import.apply`，只有 User）。`code` 只对项目有效：导入后的项目代码（先转大写，按项目代码的规则校验）。
    pub fn import_source(
        &self,
        principal: &Principal,
        from: &ImportFrom,
        code: Option<&str>,
    ) -> Result<Value, DomainError> {
        capability::require(principal, Capability::ImportApply)?;
        let code = match code.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => {
                let c = keys::normalize(c);
                if !crate::project::valid_code(&c) {
                    return Err(DomainError::new(
                        ErrorCode::INVALID_ARGUMENT,
                        "项目代码须以大写字母开头，2–12 位大写字母、数字或连字符",
                    )
                    .detail("field", "code")
                    .reason("PROJECT_CODE_FORMAT"));
                }
                Some(c)
            }
            None => None,
        };
        let x = self.exchange()?;
        let at = now().to_string();
        let label = format!("{ORIGIN}/{}", from.name);
        let opts = ImportOptions {
            exports_dir: &x.exports,
            at: &at,
            code: code.as_deref(),
            source_label: &label,
        };
        let path = self.resolve_import(from)?;
        let mut v = project_view(package::import_project(
            self.store(),
            ImportSource::Package(&path),
            &opts,
        ))?;
        v["source"] = from.view();
        Ok(v)
    }
}

fn project_view(r: Result<package::Imported, PackageError>) -> Result<Value, DomainError> {
    let i = r.map_err(package_error)?;
    Ok(json!({
        "kind": "PROJECT",
        "projectId": i.project_id,
        "code": i.code,
        "name": i.name,
        "sourceCode": i.source_code,
        "generation": i.generation,
        "attachments": i.attachments,
        "sessionsClosed": i.sessions_closed,
    }))
}
