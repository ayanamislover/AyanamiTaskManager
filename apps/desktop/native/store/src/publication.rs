//! 3.x 数据根 `N` 的发布与启动判定：准入、全新安装、清单 `M` 与权威记录 `A` 的原子写、隔离、启动状态。
//!
//! 只管文件与状态；进程级的事（单实例互斥、旧版是否静止、起不起入口）由宿主决定，这里给出判定结果。
//! 发布之前不起任何入口：[`decide`] 返回 [`Startup::Published`] 之前，宿主不应启动服务。
//!
//! 2.x → 3.x 的转换已移除（ATM-D-806），最后一个能转换的版本是 [`LAST_CONVERTING_VERSION`]。旧根 `L` 里还有没转换过的
//! 2.x 数据时停在 [`Startup::LegacyOnly`]：不建空库、不动 `L`。`M` 的字段与文件名照旧（`conversion.json`）：已经
//! 转换过的数据根带着它们，回退到之前的 3.x 也要读。
//!
//! 布局（`N` 是新根）：
//! - `N\conversion.json`：清单 `M`；`N\authority.json`：权威记录 `A`；
//! - `N\staging\<g>\data\`：正在建的空库；
//! - `N\data\`：发布物（`atm.sqlite` 及其旁边的 `artifacts\`、`sync\`、`dispatch\`），由 `staging\<g>\data\` 整体改名而来；
//! - `N\quarantine\`、`N\superseded\`：隔离与封存，按 generation 整体移入；
//! - `N\runtime\service.lock`：准入的 lease；`N\runtime\seal.json`：进行中的封存 / 隔离（重入时据此续做）。

use crate::jsjson::{self, Value};
use atm_install_state::is_path_name;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

/// 最后一个带 2.x 转换的版本：只有 2.x 数据时，先用它转换一次再升级。
pub const LAST_CONVERTING_VERSION: &str = "3.5.0";

/// 全新安装写进 `M.converter_version` 的值（这个字段现在只为格式不变）。
const CONVERTER_VERSION: &str = "atm-store-legacy/1";

// ---------------------------------------------------------------- 布局

/// 新根 `N` 下的各个位置。
#[derive(Clone, Debug)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Layout {
        Layout { root: root.into() }
    }
    pub fn manifest(&self) -> PathBuf {
        self.root.join("conversion.json")
    }
    pub fn authority(&self) -> PathBuf {
        self.root.join("authority.json")
    }
    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    pub fn database(&self) -> PathBuf {
        self.data().join("atm.sqlite")
    }
    pub fn staging(&self, generation: &str) -> PathBuf {
        self.root.join("staging").join(generation)
    }
    pub fn runtime(&self) -> PathBuf {
        self.root.join("runtime")
    }
    pub(crate) fn seal_intent(&self) -> PathBuf {
        self.runtime().join("seal.json")
    }
}

// ---------------------------------------------------------------- 错误

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    Store(crate::StoreError),
    /// 前提不满足，动手之前就拒绝。
    Refused(String),
    /// 测试注入的中断（模拟进程被杀）。
    Interrupted(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Sqlite(e) => write!(f, "{e}"),
            Error::Store(e) => write!(f, "{e}"),
            Error::Refused(why) => write!(f, "refused: {why}"),
            Error::Interrupted(at) => write!(f, "interrupted at {at}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Sqlite(e)
    }
}

impl From<crate::StoreError> for Error {
    fn from(e: crate::StoreError) -> Error {
        Error::Store(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

// ---------------------------------------------------------------- 原子写

/// 改名，落盘之后才返回（07 §1）：共用的持久化契约（[`atm_install_state::durable::rename`]，
/// `MoveFileExW(WRITE_THROUGH [| REPLACE_EXISTING])`，共享冲突退避重试）。不替换时目标已存在就失败（发布与封存都不覆盖）。
fn rename_durable(from: &Path, to: &Path, replace: bool) -> std::io::Result<()> {
    atm_install_state::durable::rename(from, to, replace)
}

/// IO 错误带上操作与路径：诊断时光有「系统找不到指定的文件」无从下手。
fn located(e: std::io::Error, what: &str, path: &dyn std::fmt::Display) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{what} {path}: {e}"))
}

trait Located<T> {
    fn at(self, what: &str, path: &Path) -> std::io::Result<T>;
}

impl<T> Located<T> for std::io::Result<T> {
    fn at(self, what: &str, path: &Path) -> std::io::Result<T> {
        self.map_err(|e| located(e, what, &path.display()))
    }
}

/// 先写同目录的临时文件并刷盘，再落盘地改名替换：替换要么是旧的、要么是新的（[`atm_install_state::durable::write_atomic`]）。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atm_install_state::durable::write_atomic(path, bytes)
}

fn is_sha256_hex(d: &str) -> bool {
    d.len() == 64
        && d.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut f = File::open(path).at("open", path)?;
    std::io::copy(&mut f, &mut h).at("read", path)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

// ---------------------------------------------------------------- 清单 M

/// 转换时枚举到的一个 2.x 源文件（只为原样保留已有的 `M`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub rel: String,
    pub size: u64,
    /// 修改时间，Unix 毫秒。只用于排读取顺序，不参与判定（07 §6）。
    pub mtime_ms: i64,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Snapshot,
    Import,
    Verify,
    Publishing,
    Published,
    /// 这次尝试失败了：staging 保留供诊断，下次启动按 S3 丢弃重来。
    Failed,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Snapshot => "SNAPSHOT",
            Phase::Import => "IMPORT",
            Phase::Verify => "VERIFY",
            Phase::Publishing => "PUBLISHING",
            Phase::Published => "PUBLISHED",
            Phase::Failed => "FAILED",
        }
    }
    fn parse(s: &str) -> Option<Phase> {
        Some(match s {
            "SNAPSHOT" => Phase::Snapshot,
            "IMPORT" => Phase::Import,
            "VERIFY" => Phase::Verify,
            "PUBLISHING" => Phase::Publishing,
            "PUBLISHED" => Phase::Published,
            "FAILED" => Phase::Failed,
            _ => return None,
        })
    }
}

/// `N\conversion.json`（07 §1）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub converter_version: String,
    /// `L`；全新安装（S1）时为 `None`。
    pub source_root: Option<String>,
    pub source_files: Vec<SourceFile>,
    pub business_digest: BTreeMap<String, String>,
    /// 用户点名舍弃的不可转换项目（`ConvertOptions::accept_unconvertible`）。§6 重算 business_digest' 时照样传，
    /// 否则同一个源会因为这些项目转换失败而得出 UNKNOWN。
    pub accepted_unconvertible: Vec<String>,
    pub generation: String,
    pub phase: Phase,
    /// `report.json` 的 sha256。
    pub verify_digest: Option<String>,
    /// 发布物里库之外的文件集合（附件、sync、dispatch）的摘要；S4 据此与库内 generation 一起认发布物。
    pub publication_digest: Option<String>,
    /// 转换时刻：落定与 `updated_at` 都用它，§6 重算 business_digest 也要用同一个。
    pub started_at: String,
    pub published_at: Option<String>,
    /// FAILED 的原因（不含正文与密钥）。
    pub failure: Option<String>,
}

fn s(v: &str) -> Value {
    Value::String(v.to_string())
}

fn opt(v: &Option<String>) -> Value {
    v.as_deref().map_or(Value::Null, s)
}

fn field<'v>(v: &'v Value, key: &str) -> Option<&'v Value> {
    match v {
        Value::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    match field(v, key) {
        Some(Value::String(x)) => Some(x.clone()),
        _ => None,
    }
}

fn opt_text(v: &Value, key: &str) -> Option<Option<String>> {
    match field(v, key) {
        Some(Value::String(x)) => Some(Some(x.clone())),
        Some(Value::Null) => Some(None),
        _ => None,
    }
}

impl Manifest {
    pub fn to_json(&self) -> String {
        let files = self
            .source_files
            .iter()
            .map(|f| {
                Value::Object(vec![
                    ("rel".into(), s(&f.rel)),
                    ("size".into(), Value::Number(f.size as f64)),
                    ("mtime".into(), Value::Number(f.mtime_ms as f64)),
                    ("sha256".into(), s(&f.sha256)),
                ])
            })
            .collect();
        let digest = self
            .business_digest
            .iter()
            .map(|(k, v)| (k.clone(), s(v)))
            .collect();
        jsjson::jcs(&Value::Object(vec![
            ("schema".into(), Value::Number(1.0)),
            ("converter_version".into(), s(&self.converter_version)),
            ("source_root".into(), opt(&self.source_root)),
            ("source_files".into(), Value::Array(files)),
            ("business_digest".into(), Value::Object(digest)),
            (
                "accepted_unconvertible".into(),
                Value::Array(self.accepted_unconvertible.iter().map(|p| s(p)).collect()),
            ),
            ("generation".into(), s(&self.generation)),
            ("phase".into(), s(self.phase.as_str())),
            ("verify_digest".into(), opt(&self.verify_digest)),
            ("publication_digest".into(), opt(&self.publication_digest)),
            ("started_at".into(), s(&self.started_at)),
            ("published_at".into(), opt(&self.published_at)),
            ("failure".into(), opt(&self.failure)),
        ]))
    }

    /// 形状不对就是损坏（`None`），不猜缺省值。
    pub fn parse(text_: &str) -> Option<Manifest> {
        let v = jsjson::parse_value(text_).ok().flatten()?;
        if !matches!(field(&v, "schema"), Some(Value::Number(n)) if *n == 1.0) {
            return None;
        }
        let mut source_files = Vec::new();
        match field(&v, "source_files")? {
            Value::Array(items) => {
                for f in items {
                    let num = |k: &str| match field(f, k) {
                        Some(Value::Number(n)) if n.fract() == 0.0 => Some(*n),
                        _ => None,
                    };
                    source_files.push(SourceFile {
                        rel: text(f, "rel")?,
                        size: num("size")? as u64,
                        mtime_ms: num("mtime")? as i64,
                        sha256: text(f, "sha256")?,
                    });
                }
            }
            _ => return None,
        }
        let business_digest = match field(&v, "business_digest")? {
            Value::Object(entries) => entries
                .iter()
                .map(|(k, x)| match x {
                    Value::String(d) => Some((k.clone(), d.clone())),
                    _ => None,
                })
                .collect::<Option<_>>()?,
            _ => return None,
        };
        let accepted_unconvertible = match field(&v, "accepted_unconvertible")? {
            Value::Array(items) => items
                .iter()
                .map(|x| match x {
                    Value::String(p) => Some(p.clone()),
                    _ => None,
                })
                .collect::<Option<_>>()?,
            _ => return None,
        };
        // 摘要只收 64 位小写十六进制；PUBLISHING 与 PUBLISHED 必须有发布物摘要（S4 靠它认发布物）。
        let publication_digest = opt_text(&v, "publication_digest")?;
        let phase = Phase::parse(&text(&v, "phase")?)?;
        match &publication_digest {
            Some(d) if !is_sha256_hex(d) => return None,
            None if matches!(phase, Phase::Publishing | Phase::Published) => return None,
            _ => {}
        }
        Some(Manifest {
            converter_version: text(&v, "converter_version")?,
            source_root: opt_text(&v, "source_root")?,
            source_files,
            business_digest,
            accepted_unconvertible,
            // generation 拼进 `N\staging\<g>` 与封存目录名：不是单独一层就按损坏处理（W4i peer r3 P1-01）。
            generation: text(&v, "generation").filter(|g| is_path_name(g))?,
            phase,
            verify_digest: opt_text(&v, "verify_digest")?,
            publication_digest,
            started_at: text(&v, "started_at")?,
            published_at: opt_text(&v, "published_at")?,
            failure: opt_text(&v, "failure")?,
        })
    }
}

/// 读 `M`：不存在、损坏（读不出、不是合法形状）、正常。
#[derive(Clone, Debug, PartialEq, Eq)]
// 每次启动只构造一两次，不值得为大小装箱。
#[allow(clippy::large_enum_variant)]
pub enum ManifestState {
    Missing,
    Corrupt,
    Present(Manifest),
}

pub fn read_manifest(layout: &Layout) -> ManifestState {
    match std::fs::read(layout.manifest()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ManifestState::Missing,
        Err(_) => ManifestState::Corrupt,
        Ok(bytes) => match std::str::from_utf8(&bytes).ok().and_then(Manifest::parse) {
            Some(m) => ManifestState::Present(m),
            None => ManifestState::Corrupt,
        },
    }
}

pub fn write_manifest(layout: &Layout, m: &Manifest) -> std::io::Result<()> {
    write_atomic(&layout.manifest(), m.to_json().as_bytes())
}

// ---------------------------------------------------------------- 权威记录 A

/// `N\authority.json`（07 §1）。`by` 取 `publish`、`setup-rollback`、`user-choice`、`resume-after-rollback`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    /// `v3` 或 `legacy`。
    pub authority: String,
    pub by: String,
    pub txn: Option<String>,
    pub at: String,
    /// 这条记录绑定的 generation（B3：与 `M.generation` 对不上就按冲突处理）。
    pub generation: Option<String>,
    /// 用户选「沿用 3.0」时接受的 business_digest'（07 §7，W3e）。只有完整摘要能被接受：
    /// 比较是 UNKNOWN 时没有东西可绑，那次选择只放行当次，下一次比较仍是 UNKNOWN 就再冲突（07 §6）。
    pub accepted_source_digest: Option<BTreeMap<String, String>>,
}

impl Authority {
    pub fn to_json(&self) -> String {
        let accepted = self
            .accepted_source_digest
            .as_ref()
            .map_or(Value::Null, |d| {
                Value::Object(d.iter().map(|(k, v)| (k.clone(), s(v))).collect())
            });
        jsjson::jcs(&Value::Object(vec![
            ("authority".into(), s(&self.authority)),
            ("by".into(), s(&self.by)),
            ("txn".into(), opt(&self.txn)),
            ("at".into(), s(&self.at)),
            ("generation".into(), opt(&self.generation)),
            ("accepted_source_digest".into(), accepted),
        ]))
    }

    pub fn parse(text_: &str) -> Option<Authority> {
        let v = jsjson::parse_value(text_).ok().flatten()?;
        let authority = text(&v, "authority")?;
        if authority != "v3" && authority != "legacy" {
            return None;
        }
        let accepted = match field(&v, "accepted_source_digest") {
            None | Some(Value::Null) => None,
            Some(Value::Object(entries)) => Some(
                entries
                    .iter()
                    .map(|(k, x)| match x {
                        Value::String(d) => Some((k.clone(), d.clone())),
                        _ => None,
                    })
                    .collect::<Option<_>>()?,
            ),
            Some(_) => return None,
        };
        Some(Authority {
            authority,
            by: text(&v, "by")?,
            txn: opt_text(&v, "txn")?,
            at: text(&v, "at")?,
            generation: opt_text(&v, "generation")?,
            accepted_source_digest: accepted,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorityState {
    Missing,
    Corrupt,
    Present(Authority),
}

pub fn read_authority(layout: &Layout) -> AuthorityState {
    match std::fs::read(layout.authority()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AuthorityState::Missing,
        Err(_) => AuthorityState::Corrupt,
        Ok(bytes) => match std::str::from_utf8(&bytes).ok().and_then(Authority::parse) {
            Some(a) => AuthorityState::Present(a),
            None => AuthorityState::Corrupt,
        },
    }
}

pub fn write_authority(layout: &Layout, a: &Authority) -> std::io::Result<()> {
    write_atomic(&layout.authority(), a.to_json().as_bytes())
}

// ---------------------------------------------------------------- 准入

/// 旧版是否静止（07 §2 第 2 条），由宿主判定：lease、进程映像路径、安装事务的 FENCE。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quiesce {
    Quiet,
    /// 旧版还在运行，或者判定不了：进 `WAIT_LEGACY_QUIESCE`，不启动。
    Wait(String),
}

/// 拿到了准入：持有 `N\runtime\service.lock` 的独占锁，直到它被丢弃。
#[derive(Debug)]
pub struct Admission {
    _lock: File,
}

#[derive(Debug)]
pub enum AdmitError {
    /// 另一个实例持有 lease（F7）。
    AlreadyRunning,
    /// 旧版还没静止。
    WaitLegacyQuiesce(String),
    Io(std::io::Error),
}

/// 准入：先拿 `N` 的 lease，再问旧版是否静止。两步都过才能启动。
pub fn admit(
    layout: &Layout,
    legacy: impl FnOnce() -> Quiesce,
) -> std::result::Result<Admission, AdmitError> {
    atm_install_state::startup::create_root(&layout.root).map_err(AdmitError::Io)?;
    std::fs::create_dir_all(layout.runtime()).map_err(AdmitError::Io)?;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(layout.runtime().join("service.lock"))
        .map_err(AdmitError::Io)?;
    match f.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Err(AdmitError::AlreadyRunning),
        Err(std::fs::TryLockError::Error(e)) => return Err(AdmitError::Io(e)),
    }
    match legacy() {
        Quiesce::Quiet => Ok(Admission { _lock: f }),
        Quiesce::Wait(reason) => Err(AdmitError::WaitLegacyQuiesce(reason)),
    }
}

// ---------------------------------------------------------------- 启动判定

/// 07 §4 的判定结果。
#[derive(Clone, Debug, PartialEq, Eq)]
// 每次启动只构造一两次，不值得为大小装箱。
#[allow(clippy::large_enum_variant)]
pub enum Startup {
    /// 上一次封存 / 隔离被打断：先 [`seal`] 续做完，再重新判定。
    ResumeSeal,
    /// S1：`L` 不存在，也没有 `M`：建空库。
    FreshInstall,
    /// `L` 里有 2.x 数据，`N` 里没有可以服务的 3.x 数据（或者回退到 2.x 之后以 2.x 为准）。这个版本不带转换：
    /// 不建空库、不动 `L` 也不动 `N`，告诉用户先装 [`LAST_CONVERTING_VERSION`] 转换一次。
    LegacyOnly { reason: String },
    /// S3：一次没做完的全新安装（`M` 没有 `source_root`、停在改名之前）：[`discard_attempt`] 后重新判定。
    Restart { generation: String },
    /// S4：`M` 停在 PUBLISHING，发布物的 generation 与文件摘要都与 `M` 一致：[`finish_publishing`]。
    FinishPublishing { generation: String },
    /// S4 的另一支与 S5：发布物不可信（身份不一致、读不出，或 `M` 缺失 / 损坏）。
    /// [`seal`]`(Quarantine)` 后重新判定。`M` 缺失或损坏时发布物绝不打开。`L` 还在时不走这条（[`Startup::Untrusted`]）。
    Quarantine { reason: String },
    /// 同样是发布物不可信，但 `L` 里还有 2.x 数据：隔离走之后只剩 2.x 数据，会让用户以为从没转换过。不动任何文件，
    /// 和 [`Startup::Damaged`] 一样报损坏，等用户用 `atm recover --offline` 从备份恢复。
    Untrusted { generation: String, reason: String },
    /// S6：`M` 是 PUBLISHED，库内 generation 一致：开放入口。
    Published(Manifest),
    /// S6 之前：`M` 是 PUBLISHED，可这一代的库缺失或读不出（页损坏、被别的程序锁着）。3.0 里可能已经有用户写入，
    /// 隔离后建空库会让它们悄悄消失（W8f-3 掉电演练）：不服务、不动任何文件，等用户用
    /// `atm recover --offline` 从这一代的备份恢复。与 generation 对不上（S5）不同，这里没有证据说库不是这一代的。
    Damaged { generation: String, reason: String },
}

/// 发布物在不在：`N\data\` 里有任何东西都算在。
fn publication_exists(layout: &Layout) -> bool {
    std::fs::read_dir(layout.data()).is_ok_and(|mut d| d.next().is_some())
}

/// 这台机器的 `N` 在动任何数据之前有没有过数据（ADR-018 第 2 节「升级的老用户」第一步）。
///
/// 满足任一即为真：清单 `Present`（任何阶段）或 `Corrupt`；发布物存在（`N\data` 非空，与
/// [`publication_exists`] 同一口径）；封存意图存在；以上任何一项读不出（`NotFound` 以外的错误）。
/// 未知一律按「有过数据」处理。三者都确定为空时才为假。只读，不建任何目录。
pub fn had_data(layout: &Layout) -> bool {
    let manifest = match std::fs::symlink_metadata(layout.manifest()) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    let published = match std::fs::read_dir(layout.data()) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    let sealing = match std::fs::symlink_metadata(layout.seal_intent()) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    manifest || published || sealing
}

/// 库内的 `app_meta.generation`。只在 `M` 可信时调用。
fn published_generation(layout: &Layout, scratch: &Path) -> Option<String> {
    read_published_generation(layout, scratch).ok()
}

/// [`Startup::Damaged`] 的原因以它开头：库没坏，是别的程序一直在写、冻结不了。安装探测据此拒绝，而不是放行。
pub const BUSY: &str = "the database is busy";

/// 同上，读不出时说明原因（[`Startup::Damaged`] 带给用户）。
///
/// 判定不写 `N` 的库与它旁边的任何文件（[`crate::detached`]）：安装探测在旧版还在服务时也用它；坏库在 S5′ 要
/// 原样留给用户恢复，读写连接关闭时的 checkpoint 会改掉它的字节（W8 关口 peer r1 P1-01 / P1-02）。
///
/// 读的是 SQLite 正常打开时会看到的已提交状态：`-wal` 有帧就连同它一起读（在副本上），热日志先在副本上回滚。
/// 不单读主文件：generation 发布后虽然不再改，主文件里那一页却可能坏了而 `-wal` 里的是好的，单读主文件会把
/// 可读的错值当成代际不符、隔离掉这一代（W8 关口 peer r2 P1-01）。热日志本身留给服务正常打开时回滚。
/// 别的程序一直在写、冻结不了（[`crate::detached::Error::Busy`]）也算读不出：不是这一代的证据。
fn read_published_generation(
    layout: &Layout,
    scratch: &Path,
) -> std::result::Result<String, String> {
    let db = layout.database();
    if !db.is_file() {
        return Err("the database is missing".into());
    }
    let query = |c: &Connection| {
        c.query_row("SELECT generation FROM app_meta", [], |r| {
            r.get::<_, String>(0)
        })
    };
    crate::detached::read(&db, scratch, query).map_err(|e| match e {
        crate::detached::Error::Open(e) => format!("the database cannot be opened: {e}"),
        crate::detached::Error::Busy(e) => format!("{BUSY}: {e}"),
        crate::detached::Error::Read(e) => format!("the database cannot be read: {e}"),
    })
}

/// 发布物里库之外的文件：`artifacts\`、`sync\`、`dispatch\` 三个子树里 (相对路径, size, sha256) 的集合摘要。
/// 库与它的 -wal / -shm 由 generation 认，不算。只看这三个子树：库旁边会冒出别的程序的临时文件
/// （实测有 `ATM.SQLITE-SHM.tmp`，随建随删、还被占着），它们不属于发布物。列出后又消失的文件同理跳过。
/// 发布物逐个刷盘：库与 [`publication_digest`] 的三个子树。库旁边别的程序的临时文件不属于发布物，不碰。
fn flush_publication(dir: &Path) -> std::io::Result<()> {
    atm_install_state::durable::sync_file(&dir.join("atm.sqlite"))?;
    for sub in ["artifacts", "sync", "dispatch"] {
        atm_install_state::durable::sync_tree_each(&dir.join(sub), &mut || {})?;
    }
    Ok(())
}

fn publication_digest(dir: &Path) -> std::io::Result<String> {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = ["artifacts", "sync", "dispatch"]
        .into_iter()
        .map(|sub| (dir.join(sub), sub.to_string()))
        .filter(|(d, _)| d.is_dir())
        .collect();
    while let Some((d, prefix)) = stack.pop() {
        for e in std::fs::read_dir(&d).at("list", &d)? {
            let e = e.at("list", &d)?;
            let rel = format!("{prefix}/{}", e.file_name().to_string_lossy());
            let meta = match e.metadata() {
                Err(x) if gone(&x) => continue,
                m => m.at("stat", &e.path())?,
            };
            if meta.is_dir() {
                stack.push((e.path(), rel));
                continue;
            }
            match file_sha256(&e.path()) {
                Err(x) if gone(&x) => continue,
                sha => files.push((rel, meta.len(), sha?)),
            }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    h.update(b"ATM-PUBLICATION-1");
    for (rel, size, sha) in files {
        h.update(rel.as_bytes());
        h.update([0]);
        h.update(size.to_string().as_bytes());
        h.update([0]);
        h.update(sha.as_bytes());
        h.update([0]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `L` 在不在。setup 维护的 `current` junction 不属于业务数据（07 §1）：
/// 只剩它、或者什么都没有的 `L` 当作不在。从没装过 2.x 的机器首装 3.x，setup 的 FENCE 先在 `L` 里建好
/// `current`，宿主随后才判定；把它当成 2.x 数据根，全新安装就永远起不来（W8b 演练）。
/// 读不了目录时返回错误，由调用方 fail closed。
///
/// 共享的 Agent 文档资产（[`shared_agent_asset`]）同理：3.x 每次启动都往 `L` 里装指南、docs 与 skills。
/// 它们不是 2.x 的数据。
#[cfg(windows)]
pub fn legacy_present(legacy: &Path) -> std::io::Result<bool> {
    let entries = match std::fs::read_dir(legacy) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    for entry in entries {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        if !name.eq_ignore_ascii_case("current") && !shared_agent_asset(&name) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 2.x 只有 Windows 版：旧根里除了共享的 Agent 文档，多出来的只会是 Finder 的 `.DS_Store` 之类。
#[cfg(not(windows))]
pub fn legacy_present(_legacy: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// `L` 下共享的 Agent 文档资产（00 决定 #6）：`ATM_AGENT_GUIDE.md`、`docs`、`skills` 三件本体，以及装它们
/// 时的 `<件>.<staging|backup|backup-committed>-<16 位小写十六进制>`。当前运行的版本每次启动维护它们，和 setup
/// 的 `current` 一样不是 2.x 的业务数据。名字与
/// agents/src/docs.rs 的 `COMPONENTS` / `KINDS` 是同一份，用例钉住两边。
pub fn shared_agent_asset(name: &str) -> bool {
    const COMPONENTS: [&str; 3] = ["ATM_AGENT_GUIDE.md", "docs", "skills"];
    const KINDS: [&str; 3] = ["backup-committed", "staging", "backup"];
    COMPONENTS.iter().any(|c| {
        if name.eq_ignore_ascii_case(c) {
            return true;
        }
        let Some(rest) = name.strip_prefix(c).and_then(|r| r.strip_prefix('.')) else {
            return false;
        };
        KINDS.iter().any(|k| {
            rest.strip_prefix(k)
                .and_then(|r| r.strip_prefix('-'))
                .is_some_and(|nonce| {
                    nonce.len() == 16
                        && nonce
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
        })
    })
}

/// 07 §4：只看 `M`、发布物的身份与有没有进行中的封存。`legacy_exists` 是 `L` 在不在（[`legacy_present`]）。
/// 发布之后服务会往附件、sync、dispatch 里写，所以 S6 只认库内 generation；文件摘要只在 S4（服务还没起过）比。
///
/// 不写发布物（[`read_published_generation`]）；要在副本上读时，副本放在 `N\runtime\detached-read\`。
pub fn decide(layout: &Layout, legacy_exists: bool) -> Startup {
    decide_reading(
        layout,
        legacy_exists,
        &layout.runtime().join("detached-read"),
    )
}

/// 同 [`decide`]，副本放在 `scratch`：安装探测连 `N\runtime` 也不许写，副本放在安装根。
///
/// `L` 还在时，隔离发布物、丢弃空库的尝试都必然以「只有 2.x 的数据」收场：直接给出结论，不先挪走或删掉 `N` 里的东西。
pub fn decide_reading(layout: &Layout, legacy_exists: bool, scratch: &Path) -> Startup {
    match judge(layout, legacy_exists, scratch) {
        Startup::Quarantine { reason } if legacy_exists => match read_manifest(layout) {
            // 停在 PUBLISHING 的这一代从没服务过，里面没有用户写入：由能转换的版本重来。
            ManifestState::Present(m) if m.phase == Phase::Publishing => {
                Startup::LegacyOnly { reason }
            }
            ManifestState::Present(m) => Startup::Untrusted {
                generation: m.generation,
                reason,
            },
            _ => Startup::Untrusted {
                generation: authority_generation(layout).unwrap_or_else(|| "unknown".into()),
                reason,
            },
        },
        Startup::Restart { .. } if legacy_exists => Startup::LegacyOnly {
            reason: not_converted(layout),
        },
        other => other,
    }
}

fn judge(layout: &Layout, legacy_exists: bool, scratch: &Path) -> Startup {
    if layout.seal_intent().exists() {
        return Startup::ResumeSeal;
    }
    let m = match read_manifest(layout) {
        ManifestState::Present(m) => m,
        state => {
            return if publication_exists(layout) {
                // S5：M 缺失或损坏，发布物不可信，绝不打开。
                Startup::Quarantine {
                    reason: if state == ManifestState::Corrupt {
                        "the manifest is corrupt".into()
                    } else {
                        "the manifest is missing".into()
                    },
                }
            } else if legacy_exists {
                Startup::LegacyOnly {
                    reason: not_converted(layout),
                }
            } else {
                Startup::FreshInstall
            };
        }
    };
    let published = publication_exists(layout);
    let generation = m.generation.clone();
    match m.phase {
        Phase::Snapshot | Phase::Import | Phase::Verify | Phase::Failed if published => {
            Startup::Quarantine {
                // 还没走到 PUBLISHING，却有发布物：不是这个 M 的。
                reason: format!(
                    "a publication exists while generation {} is {}",
                    m.generation,
                    m.phase.as_str()
                ),
            }
        }
        // 之前的版本转换到一半：这里续不了，清单与暂存原样留给能转换的版本。`L` 这时不在（被移走、改了路径、盘没挂上）
        // 也一样：暂存里可能是仅存的一份。
        _ if !published && m.phase != Phase::Published && m.source_root.is_some() => {
            Startup::LegacyOnly {
                reason: format!(
                    "the conversion of the 2.x data in {} stopped at {}; its unfinished copy is kept in {}",
                    m.source_root.as_deref().unwrap_or_default(),
                    m.phase.as_str(),
                    layout.staging(&m.generation).display()
                ),
            }
        }
        // 全新安装在改名之前被打断：什么都没发布，按 S3 丢弃后重新判定。
        Phase::Snapshot | Phase::Import | Phase::Verify | Phase::Failed => {
            Startup::Restart { generation }
        }
        Phase::Publishing if !published => Startup::Restart { generation },
        Phase::Publishing => {
            // 只有「实际读出的摘要」与「M 里合法的摘要」相等才算同一份；读失败不能变成可相等的缺省值。
            let same_files = match (publication_digest(&layout.data()), &m.publication_digest) {
                (Ok(actual), Some(expected)) => actual == *expected,
                _ => false,
            };
            match published_generation(layout, scratch) {
                Some(g) if g == m.generation && same_files => Startup::FinishPublishing {
                    generation: m.generation,
                },
                Some(g) if g == m.generation => Startup::Quarantine {
                    reason: format!(
                        "the published files of generation {} do not match the manifest",
                        m.generation
                    ),
                },
                Some(g) => Startup::Quarantine {
                    reason: format!(
                        "the publication is generation {g}, the manifest says {}",
                        m.generation
                    ),
                },
                None => Startup::Quarantine {
                    reason: format!("generation {} has no readable publication", m.generation),
                },
            }
        }
        Phase::Published => match read_published_generation(layout, scratch) {
            // 回退到 2.x 时记下「以 2.x 为准」：之后的写入都在 2.x 里，不能悄悄改用转换时的旧数据。
            Ok(g) if g == m.generation && legacy_exists && legacy_is_authority(layout) => {
                Startup::LegacyOnly {
                    reason: "2.x was the version in use after a rollback".into(),
                }
            }
            Ok(g) if g == m.generation => Startup::Published(m),
            Ok(g) => Startup::Quarantine {
                reason: format!(
                    "the publication is generation {g}, the manifest says {}",
                    m.generation
                ),
            },
            Err(reason) => Startup::Damaged {
                generation: m.generation,
                reason,
            },
        },
    }
}

/// `N` 里什么都没有、`L` 里有数据：说明原因。隔离区里有东西时一并说出来，不让它看起来像「从没有过 3.x 数据」。
fn not_converted(layout: &Layout) -> String {
    let quarantine = layout.root.join("quarantine");
    let kept = std::fs::read_dir(&quarantine).is_ok_and(|mut d| d.next().is_some());
    let mut reason = "the 2.x data was never converted".to_string();
    if kept {
        reason.push_str(&format!(
            "; 3.x data that could not be trusted is kept in {}",
            quarantine.display()
        ));
    }
    reason
}

/// `A` 明确写着以 2.x 为准（安装器回退到 2.x 时写的）。缺失、损坏都不算：`M` 与库对得上就是 3.x 的数据，
/// `L` 一个字节都没动，照常服务不会丢东西。
fn legacy_is_authority(layout: &Layout) -> bool {
    matches!(read_authority(layout), AuthorityState::Present(a) if a.authority == "legacy")
}

/// `A` 记着的 3.x 这一代。`M` 缺失或损坏时靠它认出该用哪一代的备份。
pub(crate) fn authority_generation(layout: &Layout) -> Option<String> {
    match read_authority(layout) {
        AuthorityState::Present(a) if a.authority == "v3" => {
            a.generation.filter(|g| is_path_name(g))
        }
        _ => None,
    }
}

/// 发布的库自己记着的那一代；读不出是 `None`。
pub(crate) fn own_generation(layout: &Layout) -> Option<String> {
    published_generation(layout, &layout.runtime().join("detached-read"))
}

/// 离线恢复换进了 `generation` 的备份、而 `M` 缺失、损坏或记着另一代：按换进来的发布物写一份 PUBLISHED 的 `M`。
/// 还读得出的 `M` 留着转换来源与摘要：回退到还会比较 2.x 的版本时要用。
pub(crate) fn rewrite_manifest(layout: &Layout, generation: &str, at: &str) -> std::io::Result<()> {
    let publication_digest = Some(publication_digest(&layout.data())?);
    let m = match read_manifest(layout) {
        ManifestState::Present(m) => Manifest {
            generation: generation.to_string(),
            publication_digest,
            ..m
        },
        _ => Manifest {
            converter_version: CONVERTER_VERSION.to_string(),
            source_root: None,
            source_files: Vec::new(),
            business_digest: BTreeMap::new(),
            accepted_unconvertible: Vec::new(),
            generation: generation.to_string(),
            phase: Phase::Published,
            verify_digest: None,
            publication_digest,
            started_at: at.to_string(),
            published_at: Some(at.to_string()),
            failure: None,
        },
    };
    write_manifest(layout, &m)
}

// ---------------------------------------------------------------- 封存与隔离

/// 封存（被 2.x 取代、整体留存）或隔离（不可信、不打开）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seal {
    Superseded,
    Quarantine,
}

impl Seal {
    fn dir(self) -> &'static str {
        match self {
            Seal::Superseded => "superseded",
            Seal::Quarantine => "quarantine",
        }
    }
}

/// 要拼进路径的 generation 在动手之前核对：只能是单独一层（[`is_path_name`]）。
fn path_name(name: &str) -> Result<&str> {
    if is_path_name(name) {
        Ok(name)
    } else {
        Err(Error::Refused(format!("{name:?} is not a plain name")))
    }
}

fn stamp(at: &str) -> String {
    at.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// 07 §5：把整个 generation（`N\data\` 全部、`M` 与 `A` 的副本）移进 `N\<quarantine|superseded>\<g>-<ts>\`。
/// - 封存先在独占条件下 `wal_checkpoint(TRUNCATE)`；做不了（库坏了）就原样保留整套文件。隔离绝不打开库。
/// - 先把目标写进 `N\runtime\seal.json`，再移动；中断后再调用，按记下的目标续做，已在目标里的不再覆盖。
/// - 完成后删掉 `M` 与 `A`（它们的副本已在目标里），调用方随后按 S2 / S1 继续。
pub fn seal(layout: &Layout, kind: Seal, at: &str) -> Result<PathBuf> {
    seal_with(layout, kind, at, &mut |_| true)
}

/// 封存的注入点（测试模拟中途被杀）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealStep {
    /// 意图文件写好、还没移动。
    Intended,
    /// 发布物已移走、`M` 与 `A` 还没收尾。
    Moved,
    /// `M` 的副本已写好、`A` 的还没写。
    ManifestCopied,
}

/// [`seal`] 带注入点：`stop` 返回 `false` 时就地中断。
pub fn seal_with(
    layout: &Layout,
    kind: Seal,
    at: &str,
    stop: &mut dyn FnMut(SealStep) -> bool,
) -> Result<PathBuf> {
    let intent = layout.seal_intent();
    // 续做时以意图文件为准（种类与目标都不变），参数里的 kind 只在新开一次时用。
    let resumed = std::fs::read_to_string(&intent).ok().and_then(|t| {
        let v = jsjson::parse_value(&t).ok().flatten()?;
        let kind = match text(&v, "kind")?.as_str() {
            "superseded" => Seal::Superseded,
            "quarantine" => Seal::Quarantine,
            _ => return None,
        };
        // name 拼在 `N\<kind>\` 下：绝对路径或 `..` 会让移动离开 N，当作没有可续做的意图（W4i peer r3 P1-01）。
        Some((kind, text(&v, "name").filter(|n| is_path_name(n))?))
    });
    let (kind, target) = match resumed {
        Some((kind, name)) => (kind, layout.root.join(kind.dir()).join(name)),
        None => {
            let generation = match read_manifest(layout) {
                ManifestState::Present(m) => m.generation,
                _ => "unknown".to_string(),
            };
            let base = layout.root.join(kind.dir());
            let mut name = format!("{generation}-{}", stamp(at));
            let mut n = 1;
            while base.join(&name).exists() {
                n += 1;
                name = format!("{generation}-{}-{n}", stamp(at));
            }
            write_atomic(
                &intent,
                jsjson::jcs(&Value::Object(vec![
                    ("kind".into(), s(kind.dir())),
                    ("name".into(), s(&name)),
                ]))
                .as_bytes(),
            )?;
            (kind, base.join(name))
        }
    };
    std::fs::create_dir_all(&target)?;
    if !stop(SealStep::Intended) {
        return Err(Error::Interrupted("SEAL"));
    }
    if kind == Seal::Superseded && layout.database().is_file() {
        // 做不了就算了：原样保留整套文件（07 §5）。
        let _ = Connection::open(layout.database())
            .and_then(|c| c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);"));
    }
    if layout.data().exists() {
        // 目标里已经有 data（上一次移过，之后又出现了新的发布物）：换个名字整体移入，不覆盖、不删除。
        let mut to = target.join("data");
        let mut n = 1;
        while to.exists() {
            n += 1;
            to = target.join(format!("data-{n}"));
        }
        rename_durable(&layout.data(), &to, false)?;
    }
    if !stop(SealStep::Moved) {
        return Err(Error::Interrupted("SEAL"));
    }
    let copies = [
        (layout.manifest(), target.join("conversion.json")),
        (layout.authority(), target.join("authority.json")),
    ];
    for (i, (from, dest)) in copies.iter().enumerate() {
        copy_complete(from, dest)?;
        if i == 0 && !stop(SealStep::ManifestCopied) {
            return Err(Error::Interrupted("SEAL"));
        }
    }
    // 原件只在两份副本都核对完整之后才删。
    for (from, _) in &copies {
        if from.exists() {
            std::fs::remove_file(from).at("remove", from)?;
        }
    }
    std::fs::remove_file(&intent).at("remove", &intent)?;
    Ok(target)
}

/// 把 `M` 或 `A` 原件的完整副本落到封存目录：原子写（临时文件、刷盘、改名），写完读回核对。
/// 重入时目标已在：
/// - 与原件逐字节相同：跳过；
/// - 是原件的真前缀（早先的复制写了一半）：按残缺件重写；
/// - 其余（另一份完整内容）：拒绝，不覆盖，原件也不删。
fn copy_complete(from: &Path, dest: &Path) -> Result<()> {
    let original = match std::fs::read(from) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        r => r.at("read", from)?,
    };
    let existing = match std::fs::read(dest) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        r => Some(r.at("read", dest)?),
    };
    match existing {
        Some(x) if x == original => return Ok(()),
        Some(x) if !original.starts_with(&x) => {
            return Err(Error::Refused(format!(
                "{} already holds different content than {}",
                dest.display(),
                from.display()
            )));
        }
        _ => {}
    }
    write_atomic(dest, &original)?;
    if std::fs::read(dest).at("read", dest)? != original {
        return Err(Error::Io(std::io::Error::other(format!(
            "the copy at {} does not match {}",
            dest.display(),
            from.display()
        ))));
    }
    Ok(())
}

// ---------------------------------------------------------------- 发布

/// PUBLISHED：先写 `A = v3 by publish`（绑定这一代），再写 `M.phase = PUBLISHED`。
///
/// 顺序不能反过来：强杀在两次写之间时 `M` 还是 PUBLISHING，发布物的身份对得上，下次启动按 S4 补完，`A` 一定写过
/// （W8 关口第 3 次完整发布链的掉电演练）。
fn publish(layout: &Layout, m: &mut Manifest, at: &str) -> Result<()> {
    write_authority(
        layout,
        &Authority {
            authority: "v3".into(),
            by: "publish".into(),
            txn: None,
            at: at.to_string(),
            generation: Some(m.generation.clone()),
            accepted_source_digest: None,
        },
    )?;
    m.phase = Phase::Published;
    m.published_at = Some(at.to_string());
    write_manifest(layout, m)?;
    let _ = std::fs::remove_dir_all(layout.staging(&m.generation).join("src"));
    Ok(())
}

/// S4：发布物身份与 `M` 一致，补写 PUBLISHED 与 `A`。
pub fn finish_publishing(layout: &Layout, at: &str) -> Result<Manifest> {
    let ManifestState::Present(mut m) = read_manifest(layout) else {
        return Err(Error::Io(std::io::Error::other("no manifest to finish")));
    };
    publish(layout, &mut m, at)?;
    Ok(m)
}

/// S1：`L` 不存在、也没有 `M`。建一个空库，走同样的 PUBLISHING → PUBLISHED，
/// `M{phase: PUBLISHED, source_root: null}`、`A = v3 by publish`。改名之后中断按 S4 补完；改名之前中断按 S3
/// 丢弃后重新判定。
pub fn fresh_install(layout: &Layout, generation: &str, at: &str) -> Result<Manifest> {
    let generation = path_name(generation)?;
    let staging = layout.staging(generation);
    let _ = std::fs::remove_dir_all(&staging);
    let data = staging.join("data");
    std::fs::create_dir_all(&data)?;
    {
        let c = crate::open(&data.join("atm.sqlite"))?;
        let (root, epoch) = (crate::events::ulid(&c)?, crate::events::ulid(&c)?);
        c.execute(
            "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, created_at, updated_at)
             VALUES (1, 1, ?1, ?2, ?3, ?4, ?4)",
            rusqlite::params![root, generation, epoch, at],
        )?;
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode = DELETE;")?;
    }
    flush_publication(&data)?;
    let mut m = Manifest {
        converter_version: CONVERTER_VERSION.to_string(),
        source_root: None,
        source_files: Vec::new(),
        business_digest: BTreeMap::new(),
        accepted_unconvertible: Vec::new(),
        generation: generation.to_string(),
        phase: Phase::Publishing,
        verify_digest: None,
        publication_digest: Some(publication_digest(&data)?),
        started_at: at.to_string(),
        published_at: None,
        failure: None,
    };
    write_manifest(layout, &m)?;
    rename_durable(&data, &layout.data(), false)?;
    publish(layout, &mut m, at)?;
    let _ = std::fs::remove_dir_all(&staging);
    Ok(m)
}

/// S3：丢弃上一次尝试的 staging 与 `M`。
pub fn discard_attempt(layout: &Layout, generation: &str) -> Result<()> {
    let _ = std::fs::remove_dir_all(layout.staging(path_name(generation)?));
    if layout.manifest().exists() {
        std::fs::remove_file(layout.manifest())?;
    }
    Ok(())
}

// ---------------------------------------------------------------- 写给桥与 CLI 的启动状态

/// `N\runtime\legacy-data.json`：宿主停在 [`Startup::LegacyOnly`] 时写，不含凭据。`atm-mcp.exe` 桥和 CLI 连不上服务时
/// 读它，向 Agent 报 `ATM_LEGACY_DATA`（要用户处理，等多久都不会好）。下一次启动能服务就删掉。
/// 不写进 `startup-state.json`：那是之前的 3.x 记数据源冲突的文件，它们把不认识的内容当成冲突。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyData {
    pub since: String,
    pub reason: String,
}

impl LegacyData {
    pub fn to_json(&self) -> String {
        jsjson::jcs(&Value::Object(vec![
            ("since".into(), s(&self.since)),
            ("reason".into(), s(&self.reason)),
        ]))
    }

    pub fn parse(text_: &str) -> Option<LegacyData> {
        let v = jsjson::parse_value(text_).ok().flatten()?;
        Some(LegacyData {
            since: text(&v, "since")?,
            reason: text(&v, "reason")?,
        })
    }
}

pub const LEGACY_DATA: &str = "legacy-data.json";

fn legacy_data_path(layout: &Layout) -> PathBuf {
    layout.runtime().join(LEGACY_DATA)
}

/// 读「只有 2.x 数据」的记录。文件在却读不出、或内容坏了，仍当作停在这里（坏文件不能变成「再等等」）。
pub fn read_legacy_data(layout: &Layout) -> Option<LegacyData> {
    let broken = |reason: String| LegacyData {
        since: String::new(),
        reason,
    };
    match std::fs::read(legacy_data_path(layout)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(broken(format!(
            "the legacy data record cannot be read: {e}"
        ))),
        Ok(bytes) => Some(
            std::str::from_utf8(&bytes)
                .ok()
                .and_then(LegacyData::parse)
                .unwrap_or_else(|| broken("the legacy data record is corrupt".into())),
        ),
    }
}

/// 启动停在 [`Startup::LegacyOnly`]：记下来。已经记着就保留原来的 `since`。
pub fn enter_legacy_data(layout: &Layout, reason: &str, at: &str) -> std::io::Result<LegacyData> {
    let state = LegacyData {
        since: match read_legacy_data(layout) {
            Some(prev) if !prev.since.is_empty() => prev.since,
            _ => at.to_string(),
        },
        reason: reason.to_string(),
    };
    std::fs::create_dir_all(layout.runtime())
        .map_err(|e| located(e, "create", &layout.runtime().display()))?;
    write_atomic(&legacy_data_path(layout), state.to_json().as_bytes())?;
    Ok(state)
}

/// 能服务了：删掉记录。本来就没有不算错。
pub fn clear_legacy_data(layout: &Layout) -> std::io::Result<()> {
    match std::fs::remove_file(legacy_data_path(layout)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(located(e, "remove", &legacy_data_path(layout).display()))
        }
        _ => Ok(()),
    }
}

/// `N\runtime\damaged.json`（W8h）：宿主最终判定已发布的这一代库读不出（[`Startup::Damaged`]，等用户
/// `atm recover --offline`）时写，不含凭据。`atm-mcp.exe` 桥和 CLI 连不上服务时读它，向 Agent 报
/// `DATABASE_DAMAGED`（要用户处理，等多久都不会好）。下一次启动这一代能服务、或 recover 恢复完，都会删掉它。
pub use atm_damaged_state::{DamagedState, Writer};

pub const DAMAGED_STATE: &str = "damaged.json";

fn damaged_state_path(layout: &Layout) -> PathBuf {
    layout.runtime().join(DAMAGED_STATE)
}

/// 读损坏状态。文件在却读不出、或内容坏了，仍当作损坏（坏文件不能变成「再等等」），原因写明。
pub fn read_damaged(layout: &Layout) -> Option<DamagedState> {
    let broken = |reason: String| DamagedState {
        since: String::new(),
        generation: String::new(),
        reason,
        writer: None,
    };
    match std::fs::read(damaged_state_path(layout)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(broken(format!("the damaged state cannot be read: {e}"))),
        Ok(bytes) => Some(
            DamagedState::parse(&bytes)
                .unwrap_or_else(|| broken("the damaged state is corrupt".into())),
        ),
    }
}

/// 宿主最终判定这一代读不出（重试也没好）时调用，`writer` 是宿主自己。同一 generation 已经记着就保留原来的 `since`。
pub fn enter_damaged(
    layout: &Layout,
    generation: &str,
    reason: &str,
    at: &str,
    writer: Option<Writer>,
) -> std::io::Result<DamagedState> {
    let since = match read_damaged(layout) {
        Some(prev) if prev.generation == generation && !prev.since.is_empty() => prev.since,
        _ => at.to_string(),
    };
    let state = DamagedState {
        since,
        generation: generation.to_string(),
        reason: reason.to_string(),
        writer,
    };
    std::fs::create_dir_all(layout.runtime())
        .map_err(|e| located(e, "create", &layout.runtime().display()))?;
    write_atomic(&damaged_state_path(layout), state.to_json().as_bytes())?;
    Ok(state)
}

/// 这一代又能读了（启动走到服务），或 recover 恢复完：删掉损坏状态。本来就没有不算错。
pub fn clear_damaged(layout: &Layout) -> std::io::Result<()> {
    match std::fs::remove_file(damaged_state_path(layout)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(located(e, "remove", &damaged_state_path(layout).display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-018 r4 P2-01：「有没有过数据」三态口径。只有清单、发布物、封存意图三者都确定为空时才为假；
    /// 清单缺失但发布物仍在（启动会走隔离）也算有过数据；读不出（这里用「本该是目录的位置是文件」制造）按有过数据。
    #[test]
    fn had_data_counts_every_trace_and_treats_unknown_as_data() {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .join("target")
            })
            .join("store-unit")
            .join("had-data");
        let _ = std::fs::remove_dir_all(&base);
        let case = |name: &str, setup: &dyn Fn(&Layout)| -> bool {
            let layout = Layout::new(base.join(name));
            std::fs::create_dir_all(&layout.root).unwrap();
            setup(&layout);
            had_data(&layout)
        };
        assert!(!case("absent-root", &|l| std::fs::remove_dir(&l.root).unwrap()));
        assert!(!case("empty", &|_| {}));
        assert!(!case("empty-data", &|l| std::fs::create_dir(l.data()).unwrap()));
        assert!(case("manifest", &|l| std::fs::write(l.manifest(), "{}").unwrap()));
        assert!(case("corrupt-manifest", &|l| {
            std::fs::write(l.manifest(), "not json").unwrap()
        }));
        assert!(case("publication-only", &|l| {
            std::fs::create_dir(l.data()).unwrap();
            std::fs::write(l.database(), b"").unwrap();
        }));
        assert!(case("seal-intent", &|l| {
            std::fs::create_dir(l.runtime()).unwrap();
            std::fs::write(l.seal_intent(), "{}").unwrap();
        }));
        // 读不出：`data` 是个文件，read_dir 报的不是 NotFound。
        assert!(case("unreadable-data", &|l| std::fs::write(l.data(), b"")
            .unwrap()));
        // 运行时目录本身（锁、日志）不算数据。
        assert!(!case("runtime-only", &|l| {
            std::fs::create_dir_all(l.runtime().join("logs")).unwrap()
        }));
        let _ = std::fs::remove_dir_all(&base);
    }
}
