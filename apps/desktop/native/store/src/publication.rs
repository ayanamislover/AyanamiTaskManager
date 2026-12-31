//! 3.x 数据根 `N` 的发布与启动判定：准入、全新安装、清单 `M` 与权威记录 `A` 的原子写、启动状态。
//!
//! 数据在不在、能不能服务，只由库决定（ATM-T-1378）：`N\data\` 里的库读得出就服务它，`M` 缺失、损坏或对不上时按库重写；读不出就停在
//! [`Startup::Damaged`]。判定与启动都不移动 `N\data\`。
//!
//! 只管文件与状态；进程级的事（单实例互斥、旧版是否静止、起不起入口）由宿主决定，这里给出判定结果。
//! 只有 [`decide`] 返回 [`Startup::Published`] 或 [`Startup::FinishPublishing`] 时才起入口。
//!
//! 2.x → 3.x 的转换已移除（ATM-D-806），最后一个能转换的版本是 [`LAST_CONVERTING_VERSION`]。旧根 `L` 里还有没转换过的
//! 2.x 数据时停在 [`Startup::LegacyOnly`]：不建空库、不动 `L`。`M` 的字段与文件名照旧（`conversion.json`）：已经
//! 转换过的数据根带着它们，回退到之前的 3.x 也要读。
//!
//! 布局（`N` 是新根）：
//! - `N\conversion.json`：清单 `M`；`N\authority.json`：权威记录 `A`；
//! - `N\staging\<g>\data\`：正在建的空库；
//! - `N\data\`：发布物（`atm.sqlite` 及其旁边的 `artifacts\`、`sync\`、`dispatch\`），由 `staging\<g>\data\` 整体改名而来；
//! - `N\quarantine\`：离线恢复换下来的旧库；之前的 3.x 也把对不上清单的库移到这里；
//! - `N\runtime\service.lock`：准入的 lease。

use atm_install_state::is_path_name;
use serde_json::{Map, Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};

/// 最后一个带 2.x 转换的版本：只有 2.x 数据时，先用它转换一次再升级。
pub const LAST_CONVERTING_VERSION: &str = "3.5.0";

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
}

// ---------------------------------------------------------------- 错误

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    Store(crate::StoreError),
    /// 前提不满足，动手之前就拒绝。
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Sqlite(e) => write!(f, "{e}"),
            Error::Store(e) => write!(f, "{e}"),
            Error::Refused(why) => write!(f, "refused: {why}"),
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

/// IO 错误带上操作与路径：诊断时光有「系统找不到指定的文件」无从下手。
fn located(e: std::io::Error, what: &str, path: &dyn std::fmt::Display) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{what} {path}: {e}"))
}

/// 先写同目录的临时文件并刷盘，再落盘地改名替换：替换要么是旧的、要么是新的（[`atm_install_state::durable::write_atomic`]）。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atm_install_state::durable::write_atomic(path, bytes)
}

// ---------------------------------------------------------------- 清单 M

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

/// `N\conversion.json`（07 §1）。只认前几项；`rest` 是之前的 3.x 要求有的其余字段，原样留着，回退时它们还要读。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub generation: String,
    pub phase: Phase,
    /// 从哪个 2.x 的旧根转换来的；全新安装时为 `None`。
    pub source_root: Option<String>,
    pub published_at: Option<String>,
    /// 之前的版本转换失败的原因。
    pub failure: Option<String>,
    pub rest: Map<String, Value>,
}

fn write_json(v: Value) -> String {
    atm_sync_protocol::jcs::to_string(&v).expect("a JSON value has no NaN or infinity")
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

impl Manifest {
    pub fn to_json(&self) -> String {
        let mut m = self.rest.clone();
        m.insert("generation".into(), json!(self.generation));
        m.insert("phase".into(), json!(self.phase.as_str()));
        m.insert("source_root".into(), json!(self.source_root));
        m.insert("published_at".into(), json!(self.published_at));
        m.insert("failure".into(), json!(self.failure));
        write_json(Value::Object(m))
    }

    /// 认不出是哪一代、停在哪一步，就是损坏（`None`）。
    pub fn parse(text_: &str) -> Option<Manifest> {
        let mut rest = match serde_json::from_str(text_).ok()? {
            Value::Object(m) => m,
            _ => return None,
        };
        // 半途的转换靠它认出来，不当成没做完的全新安装丢掉：没有这一项、或不是字符串与 null，就是损坏。
        let source_root = match rest.remove("source_root")? {
            Value::Null => None,
            v => Some(text(&v)?),
        };
        let mut take = |k: &str| rest.remove(k).and_then(|v| text(&v));
        Some(Manifest {
            // generation 拼进 `N\staging\<g>`：不是单独一层就按损坏处理（W4i peer r3 P1-01）。
            generation: take("generation").filter(|g| is_path_name(g))?,
            phase: Phase::parse(&take("phase")?)?,
            source_root,
            published_at: take("published_at"),
            failure: take("failure"),
            rest,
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
    pub at: String,
    /// 这条记录绑定的 generation（B3：与 `M.generation` 对不上就按冲突处理）。
    pub generation: Option<String>,
}

impl Authority {
    /// `txn` 之前的 3.x 要求有。
    pub fn to_json(&self) -> String {
        write_json(json!({
            "authority": self.authority, "by": self.by, "txn": null, "at": self.at,
            "generation": self.generation,
        }))
    }

    pub fn parse(text_: &str) -> Option<Authority> {
        let v: Value = serde_json::from_str(text_).ok()?;
        Some(Authority {
            authority: text(&v["authority"]).filter(|a| a == "v3" || a == "legacy")?,
            by: text(&v["by"])?,
            at: text(&v["at"])?,
            generation: text(&v["generation"]),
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
    /// S1：`L` 不存在，也没有 `M`：建空库。
    FreshInstall,
    /// `L` 里有 2.x 数据，`N` 里没有可以服务的 3.x 数据（或者回退到 2.x 之后以 2.x 为准）。这个版本不带转换：
    /// 不建空库、不动 `L` 也不动 `N`，告诉用户先装 [`LAST_CONVERTING_VERSION`] 转换一次。
    LegacyOnly { reason: String },
    /// S3：一次没做完的全新安装（`M` 没有 `source_root`、停在改名之前）：[`discard_attempt`] 后重新判定。
    Restart { generation: String },
    /// 库读得出，`M` 却对不上（缺失、损坏、停在半路、记着另一代）：[`finish_publishing`] 按库重写，照常服务。
    FinishPublishing { generation: String },
    /// S6：`M` 是 PUBLISHED，库内 generation 一致：开放入口。
    Published(Manifest),
    /// 有数据，可库缺失或读不出（页损坏、被别的程序锁着）。里面可能有用户写入，建空库会让它们悄悄消失（W8f-3 掉电演练）：
    /// 不服务、不动任何文件，等用户用 `atm recover --offline` 从这一代的备份恢复。
    Damaged { generation: String, reason: String },
}

/// 发布物在不在：`N\data\` 里有任何东西都算在。
fn publication_exists(layout: &Layout) -> bool {
    std::fs::read_dir(layout.data()).is_ok_and(|mut d| d.next().is_some())
}

/// 这台机器的 `N` 在动任何数据之前有没有过数据（ADR-018 第 2 节「升级的老用户」第一步）。
///
/// 满足任一即为真：清单 `Present`（任何阶段）或 `Corrupt`；发布物存在（`N\data` 非空，与
/// [`publication_exists`] 同一口径）；以上任何一项读不出（`NotFound` 以外的错误）。
/// 未知一律按「有过数据」处理。两者都确定为空时才为假。只读，不建任何目录。
pub fn had_data(layout: &Layout) -> bool {
    let manifest = match std::fs::symlink_metadata(layout.manifest()) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    let published = match std::fs::read_dir(layout.data()) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    manifest || published
}

/// [`Startup::Damaged`] 的原因以它开头：库没坏，是有程序独占着它。安装探测据此拒绝，而不是放行。
pub const BUSY: &str = "the database is busy";

/// 库内的 `app_meta.generation`，按已提交的状态读（[`crate::readonly`]）；读不出时说明原因（[`Startup::Damaged`]
/// 带给用户），坏库原样留给用户恢复。
fn read_published_generation(layout: &Layout) -> std::result::Result<String, String> {
    let db = layout.database();
    if !db.is_file() {
        return Err("the database is missing".into());
    }
    let generation = crate::readonly::read(&db, |c| {
        c.query_row("SELECT generation FROM app_meta", [], |r| {
            r.get::<_, String>(0)
        })
    })
    .and_then(|generation| generation)
    .map_err(|e| match crate::readonly::is_busy(&e) {
        true => format!("{BUSY}: {e}"),
        false => format!("the database cannot be read: {e}"),
    })?;
    // 它会写进清单、拼进路径：不是单独一层就当库坏了（W4i peer r3 P1-01）。
    if !is_path_name(&generation) {
        return Err(format!(
            "the database records an invalid generation {generation:?}"
        ));
    }
    Ok(generation)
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
/// agents/src/docs.rs 的 `COMPONENTS` / `KINDS` 是同一份，改一边要同时改另一边。
#[cfg(windows)]
fn shared_agent_asset(name: &str) -> bool {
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

/// 07 §4。`legacy_exists` 是 `L` 在不在（[`legacy_present`]）。
pub fn decide(layout: &Layout, legacy_exists: bool) -> Startup {
    let manifest = read_manifest(layout);
    let published = matches!(&manifest, ManifestState::Present(m) if m.phase == Phase::Published);
    if published || publication_exists(layout) {
        return match read_published_generation(layout) {
            // 回退到 2.x 时记下「以 2.x 为准」：之后的写入都在 2.x 里，不能悄悄改用转换时的旧数据。
            Ok(_) if legacy_exists && legacy_is_authority(layout) => Startup::LegacyOnly {
                reason: "2.x was the version in use after a rollback".into(),
            },
            Ok(generation) => match manifest {
                ManifestState::Present(m) if published && m.generation == generation => {
                    Startup::Published(m)
                }
                _ => Startup::FinishPublishing { generation },
            },
            Err(reason) => Startup::Damaged {
                generation: match manifest {
                    ManifestState::Present(m) => m.generation,
                    _ => authority_generation(layout).unwrap_or_else(|| "unknown".into()),
                },
                reason,
            },
        };
    }
    match manifest {
        // 之前的版本转换到一半：这里续不了，清单与暂存原样留给能转换的版本。`L` 这时不在（被移走、改了路径、盘没挂上）
        // 也一样：暂存里可能是仅存的一份。
        ManifestState::Present(m) if m.source_root.is_some() => Startup::LegacyOnly {
            reason: format!(
                "the conversion of the 2.x data in {} stopped at {}; its unfinished copy is kept in {}",
                m.source_root.as_deref().unwrap_or_default(),
                m.phase.as_str(),
                layout.staging(&m.generation).display()
            ),
        },
        _ if legacy_exists => Startup::LegacyOnly {
            reason: not_converted(layout),
        },
        // 全新安装在改名之前被打断：什么都没发布，丢弃后重新判定。
        ManifestState::Present(m) => Startup::Restart {
            generation: m.generation,
        },
        _ => Startup::FreshInstall,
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
    read_published_generation(layout).ok()
}

// ---------------------------------------------------------------- 发布

/// 要拼进路径的 generation 在动手之前核对：只能是单独一层（[`is_path_name`]）。
fn path_name(name: &str) -> Result<&str> {
    if is_path_name(name) {
        Ok(name)
    } else {
        Err(Error::Refused(format!("{name:?} is not a plain name")))
    }
}

/// 库之外没有任何文件时的 `publication_digest`（`sha256("ATM-PUBLICATION-1")`）。之前的 3.x 续做没完成的全新安装时
/// 还会比它。
const EMPTY_PUBLICATION: &str = "0b46ac3f7cce7f0d06d1652dd5b766af33e6cc7f7b0c10e2e2ec84134db9dd6f";

/// 这个版本自己写的清单；`phase` 是 PUBLISHING，[`publish`] 改成 PUBLISHED。
fn new_manifest(generation: &str, at: &str) -> Manifest {
    let rest = json!({
        "schema": 1, "converter_version": "atm-store-legacy/1", "source_files": [], "business_digest": {},
        "accepted_unconvertible": [], "verify_digest": null, "publication_digest": EMPTY_PUBLICATION,
        "started_at": at,
    });
    Manifest {
        generation: generation.to_string(),
        phase: Phase::Publishing,
        source_root: None,
        published_at: None,
        failure: None,
        rest: match rest {
            Value::Object(m) => m,
            _ => Map::new(),
        },
    }
}

/// PUBLISHED：先写 `A = v3 by publish`（绑定这一代），再写 `M.phase = PUBLISHED`。
///
/// 顺序不能反过来：强杀在两次写之间时 `M` 还不是 PUBLISHED，下次启动按库补完，`A` 一定写过
/// （W8 关口第 3 次完整发布链的掉电演练）。
fn publish(layout: &Layout, m: &mut Manifest, at: &str) -> std::io::Result<()> {
    write_authority(
        layout,
        &Authority {
            authority: "v3".into(),
            by: "publish".into(),
            at: at.to_string(),
            generation: Some(m.generation.clone()),
        },
    )?;
    m.phase = Phase::Published;
    m.published_at = Some(at.to_string());
    write_manifest(layout, m)?;
    let _ = std::fs::remove_dir_all(layout.staging(&m.generation).join("src"));
    Ok(())
}

/// 按 `N\data\` 里的库（它记着 `generation`）写 PUBLISHED 的 `M` 与 `A`。`M` 缺失、损坏、停在半路或记着另一代时用；离线恢复换进备份
/// 之后也用。还读得出的 `M` 留着转换来源：回退到还会比较 2.x 的版本时要用。
pub fn finish_publishing(layout: &Layout, generation: &str, at: &str) -> std::io::Result<()> {
    let mut m = new_manifest(generation, at);
    if let ManifestState::Present(old) = read_manifest(layout) {
        m.source_root = old.source_root;
        m.rest
            .extend(old.rest.into_iter().filter(|(_, v)| !v.is_null()));
    }
    publish(layout, &mut m, at)
}

/// S1：`L` 不存在、也没有 `M`。建一个空库，走同样的 PUBLISHING → PUBLISHED，
/// `M{phase: PUBLISHED, source_root: null}`、`A = v3 by publish`。改名之后中断按库补完；改名之前中断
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
    atm_install_state::durable::sync_file(&data.join("atm.sqlite"))?;
    let mut m = new_manifest(generation, at);
    write_manifest(layout, &m)?;
    atm_install_state::durable::rename(&data, &layout.data(), false)?;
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
        write_json(json!({ "since": self.since, "reason": self.reason }))
    }

    pub fn parse(text_: &str) -> Option<LegacyData> {
        let v: Value = serde_json::from_str(text_).ok()?;
        Some(LegacyData {
            since: text(&v["since"])?,
            reason: text(&v["reason"])?,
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

    /// ADR-018 r4 P2-01：「有没有过数据」三态口径。只有清单、发布物都确定为空时才为假；
    /// 清单缺失但发布物仍在也算有过数据；读不出（这里用「本该是目录的位置是文件」制造）按有过数据。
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
