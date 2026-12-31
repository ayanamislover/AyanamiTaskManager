//! 机器空间（同一个人的几台电脑接力）的连接器：上传、拉取、定时轮询与「立即同步」（ADR-019 WI-07 的最小实现，
//! 用户决定 ATM-D-796）。线上格式在 `atm_sync_protocol::desk`（WI-06），应用在 `atm_store::sync::apply`（WI-04）。
//!
//! ```text
//! sync_now()   一轮：收走 → 补齐（`desk_scope`）→ 上传 → 拉取 → 应用。轮询线程与手动入口共用一把锁，同一时刻只有一轮
//!   收走       外部工具直接改库留下的标脏，作为普通的本机修改写进发件表（`lifecycle::adopt`）。排在第一个请求之前：
//!              另一台不在时它们也算待上传。应用时碰上新的也先收走
//!   上传       逐项目、逐流取 PENDING 的发件记录：先写记录引用的外置块 `o/<stream>/<q>-<k>`，再按 q 组批写
//!              `b/<stream>/<q0>`（都是 CAS 0 的不可变对象，§6.10）。写成功，或 409 且解密后与本机逐字节相同（上次写成了、
//!              没来得及记）→ UPLOADED
//!   拉取       逐个在同步的项目列 `b/`，跳过水位以内的批；读批与外置块，交给 `apply::receive`。本机自己的流也看：平时
//!              水位就是本机写到的 `q`，一条不读；库退回去过（恢复备份、断电丢了最后几次写入）时把丢的那几条补回来，
//!              本机之后的写入改用一条新的流
//!   应用       收件表里待应用的逐条 `try_apply`（与 `apply::apply_ready` 同一驱动，每条一个写事务）。一条出内部
//!              错误不挡别的，留在收件表里下一轮再试
//!   密钥库     同一个通道上的密钥库条目（`crate::desk_vault`，ATM-D-797）：补齐、上传、拉取、回收。密钥库没接上
//!              或不可用时一个请求都不发；它自己的服务层错误不挡项目的同步（下一轮再试）
//!   代码       随任务带过去的半成品代码（`crate::desk_code`，ADR-021 第 4 节）：收、清、发，排在最后
//! start/stop   后台线程按间隔调 `sync_now`；stop 打断等待，等在途的这一轮做完；nudge 让下一轮马上开始
//! ```
//!
//! 局域网直连（ADR-021）用同一套：客户端在内存里留着键表，每轮开头一个请求取新增的键（[`RelayClient::refresh`]），
//! 列表都就地回答，没有变化的一轮就是这一个请求。
//!
//! 对中继的写只经 `crate::outbound`，这里只读。
//!
//! 没有实现（ATM-D-796）：检查点与回收（§6.8、§6.9；只读批，不做覆盖判断）、批合并成段、
//! 流退休、满额自动清理（§6.11：云端满时本轮报 `DESK_QUOTA_FULL`）、410 与每日核对、变更流增量读（现在每轮列一次
//! `b/`）、中继回滚补传（§6.16）、`MISSING_BLOCK` 的补读（批已收下就不再重读）、409 内容不同时换化身重编与克隆识别
//! （§6.14.2、§6.14.3：现在报 `DESK_STREAM_TAKEN`，这条流停止上传）、中继时间校准（`atm_store::sync::set_clock`）、
//! 读取重启。配对、加入空间、发布与订阅项目也不在这里（WI-09）：只认库里已经在同步的项目。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use atm_service::write::Service;
use atm_store::sync::apply::{self, Ctx, Incoming, Outcome};
use atm_store::sync::{lifecycle, outbox};
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::ids::{Inc, StreamId};
use atm_sync_protocol::desk::keys::{
    DeskKeyKind, Scope, batch_key, classify, log_prefix, record_block_key, roster_key, space_prefix,
};
use atm_sync_protocol::desk::limits::{OBJECT_MAX_PLAINTEXT, POLL};
use atm_sync_protocol::desk::record::{Body, Log, LogKind, OpKind, Row, TxRecord, pack};
use atm_sync_protocol::desk::roster::Roster;
use atm_sync_protocol::{SyncError, SyncErrorCode};
use rusqlite::OptionalExtension;
use serde_json::Value;

use crate::errors::Failure;
use crate::outbound;
use crate::relay::{Document, RelayClient, RelayError, RelayErrorCode, Usage};
use crate::transport::Cancel;

pub struct DeskOptions {
    pub service: Arc<Service>,
    /// 中继客户端（地址、应用、token 由调用方给；连接器不读任何凭据文件）。
    pub client: RelayClient,
    /// 机器空间 ID（24 位小写 hex）。
    pub space_id: String,
    pub keys: DeskKeys,
    /// 轮询间隔；省略时 `POLL`（§1）。
    pub poll: Option<Duration>,
    /// 一轮里应用了远端修改、或新订阅了项目时，逐个项目代码通知一次（[`Changed`]）。
    pub changed: Option<Changed>,
    /// 本机名：写进密钥库条目的对象，另一台电脑显示「来自哪台电脑」。省略时写空串。
    pub name: Option<String>,
}

/// 收下、应用对方一段修改的时限。一段最多几 MB，大项目第一次传过来就是满的，默认的写入时限写不完；而写不完的那一段
/// 再试多少次都一样，后面的全等着它。
const INCOMING_BUDGET: Duration = Duration::from_secs(120);

/// 「这个项目的内容被同步改过了」的通知（项目代码）。宿主把它接到手机同步的快照去抖上：远端事务里不一定带事件
/// （加入时拉下来的初始事务就不带），手机同步按全局流标脏的观察线程看不到这些修改（评审 min-r1 R1-13）。
pub type Changed = Arc<dyn Fn(&str) + Send + Sync>;

/// 一轮的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Round {
    /// 本轮补齐时新订阅的项目数（开启之后新建的、另一台新发布的）。
    pub subscribed: usize,
    /// 本轮补齐时跳过的项目数（见 `desk_scope`）。
    pub skipped: usize,
    /// 本轮标成 UPLOADED 的发件记录。
    pub uploaded: usize,
    /// 本轮新进收件表的记录。
    pub received: usize,
    pub applied: usize,
    /// 轮末收件表里暂存的条数。
    pub staged: usize,
    /// 本轮应用时出了内部错误的条数（留在收件表，下一轮再试）。
    pub failed: usize,
    /// 密钥库这一轮（ATM-D-797）。不进 `round_value`：设置页从状态里读计数。
    pub vault: crate::desk_vault::VaultRound,
    /// 随任务带过去的代码这一轮（ADR-021 第 4 节）。同样不进 `round_value`。
    pub code: crate::desk_code::CodeRound,
}

/// 云端满时给人看的话（满额自动清理推迟，ATM-D-796）。
pub const QUOTA_FULL: &str = "云端存储已满，本机的修改暂时传不上去：请在中继上清理旧数据或扩容，然后再同步（自动清理尚未实现）";

/// 409 且内容不同时给人看的话（换化身重编推迟，ATM-D-796）。
pub const STREAM_TAKEN: &str = "传出去过的同步记录与本机的对不上（可能断电丢了最后几次写入，或复制过数据目录）：先退出同步，再重新连接";

/// 写一个不可变对象的结果。
enum Put {
    /// 写好了，或云端这个键上已经是同样的内容。
    Done,
    /// 云端这个键上已有别的内容（明文）。
    Other(Vec<u8>),
}

struct Inner {
    service: Arc<Service>,
    client: RelayClient,
    space_id: String,
    keys: DeskKeys,
    poll: Duration,
    changed: Option<Changed>,
    name: String,
    /// 密钥库条目这次没能落库的版本（同名占用、条目数已满），本机密钥库有改动后再试。
    held: Mutex<crate::desk_vault::Held>,
    /// 密钥库跨轮的下载进度（只在内存里，随连接器销毁，评审 R2-1）。
    progress: Mutex<crate::desk_vault::Progress>,
    /// 密钥库这一步最近一次被当成「这一轮不做」的本机错误（码与原文）；之后成功一轮就清掉。
    /// 不算这一轮失败（项目的同步已经做完），但不能无声：设置页的状态里看得到。
    secrets_problem: Mutex<Option<String>>,
    code: Mutex<crate::desk_code::Inbox>,
    /// 同一时刻只有一轮；里面是本进程读过的批键 → 它的末尾 `q`（不用每轮重读已经收下的最后一批）。
    round: Mutex<HashMap<String, u64>>,
    last: Mutex<Option<Result<Round, Failure>>>,
    /// 最近一轮结束的时间（ISO，设置页「最近同步」）。
    last_at: Mutex<Option<String>>,
    /// 最近一次成功的那轮结束的时间（ISO）。
    last_ok_at: Mutex<Option<String>>,
    /// 读过的项目清单，按 `(键, 修订号)`。
    manifests: crate::desk_scope::Manifests,
    names: Mutex<Names>,
    /// 轮询的等待；取消它就是「现在就来一轮」（[`DeskConnector::nudge`]）。
    waiting: Mutex<Cancel>,
    /// 最近一次读到的云端用量（设置页接近上限时提示）。
    usage: Mutex<Option<Usage>>,
    /// 最近一次去读用量的时刻，成败都记（[`USAGE_EVERY`] 读一次；评审 sync-tail R2-2）。
    usage_tried: Mutex<Option<std::time::Instant>>,
}

/// 名册里的电脑名读到哪了。
#[derive(Default)]
struct Names {
    /// 读到的名册修订号（局域网：键表里的变了才重读）。
    revision: Option<f64>,
    /// 上次读的时刻（中继：隔 [`USAGE_EVERY`]，或见到不认识的机器号时重读）。
    at: Option<std::time::Instant>,
    sites: BTreeSet<u16>,
}

/// 云端用量隔多久读一次（`GET /v1/apps/{app}` 的答复带着前 500 个文档，不必每轮都读）。
pub const USAGE_EVERY: Duration = Duration::from_secs(5 * 60);

pub struct DeskConnector {
    inner: Arc<Inner>,
    poller: Mutex<Option<(Cancel, JoinHandle<()>)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn local<E: std::fmt::Debug>(e: E) -> Failure {
    Failure::Other(format!("本机库读写失败：{e:?}"))
}

/// 中继报的错里认出「云端满了」与「这台连不了别处的中继」（设置页的入口也经它，`desk_admin::public_error`）。
pub fn explain(f: Failure) -> Failure {
    match &f {
        Failure::Relay(RelayError {
            code: RelayErrorCode::InsufficientStorage,
            ..
        }) => Failure::command("DESK_QUOTA_FULL", QUOTA_FULL),
        Failure::Relay(e) if e.code == RelayErrorCode::Unsupported => {
            Failure::command("DESK_RELAY_UNSUPPORTED", &e.message)
        }
        _ => f,
    }
}

/// 主机上的同步数据丢了时给人看的话。
pub const RELAY_LOST: &str =
    "主机上的同步数据不见了：两台电脑都先退出同步，再重新连接（两边的任务都还在）";

const ADDRESS_WRONG: (&str, &str) = (
    "DESK_ADDRESS_NOT_FOUND",
    "这个地址上的不是 ATM 主机：核对主机上显示的地址和端口",
);

/// 局域网直连的错：每一种都说清是哪里不对、下一步做什么。`joined`：已经连着的一台（不是正在输码）。
pub fn explain_lan(f: Failure, joined: bool) -> Failure {
    let Failure::Relay(e) = &f else {
        return f;
    };
    let (code, message) = match e.code {
        RelayErrorCode::Network if e.is_unknown_name() => (
            "DESK_ADDRESS_NOT_FOUND",
            "找不到这个地址：核对主机上显示的地址，或改用它的 IP 地址",
        ),
        RelayErrorCode::Network => (
            "DESK_HOST_OFFLINE",
            "连不上主机：确认地址没错、主机开着 ATM、两台在同一个网络里",
        ),
        RelayErrorCode::Unauthorized if joined => (
            "DESK_CODE_CHANGED",
            "主机重新开启过，码已经换了：先在这台退出同步，再用主机上的新码连接",
        ),
        RelayErrorCode::Unauthorized => (
            "DESK_CODE_REJECTED",
            "主机不认这个码：照主机上现在显示的码再输一遍",
        ),
        RelayErrorCode::SchemaMismatch => (
            "DESK_VERSION_MISMATCH",
            "两台电脑的 ATM 版本不一样：先把两台升到同一版",
        ),
        RelayErrorCode::InsufficientStorage => (
            "DESK_QUOTA_FULL",
            "主机的磁盘满了：在主机上腾出空间后会自动接着同步",
        ),
        // 主机的错误码都在白名单里：认不出的 4xx 是别的程序（路由器的管理页之类）答的。
        RelayErrorCode::AppMismatch | RelayErrorCode::NotFound => ADDRESS_WRONG,
        RelayErrorCode::RelayError if (400..500).contains(&e.status) => ADDRESS_WRONG,
        _ => return f,
    };
    Failure::command(code, message)
}

impl DeskConnector {
    pub fn new(o: DeskOptions) -> DeskConnector {
        DeskConnector {
            inner: Arc::new(Inner {
                service: o.service,
                client: o.client,
                space_id: o.space_id,
                keys: o.keys,
                poll: o.poll.unwrap_or(POLL),
                changed: o.changed,
                name: o.name.unwrap_or_default(),
                held: Mutex::new(crate::desk_vault::Held::new()),
                progress: Mutex::new(crate::desk_vault::Progress::default()),
                secrets_problem: Mutex::new(None),
                code: Mutex::default(),
                round: Mutex::new(HashMap::new()),
                last: Mutex::new(None),
                last_at: Mutex::new(None),
                last_ok_at: Mutex::new(None),
                manifests: Mutex::default(),
                names: Mutex::default(),
                waiting: Mutex::default(),
                usage: Mutex::new(None),
                usage_tried: Mutex::new(None),
            }),
            poller: Mutex::new(None),
        }
    }

    /// 立即同步一轮（设置页「立即同步」的服务层入口）。轮询正在跑一轮时等它做完再做。
    pub fn sync_now(&self) -> Result<Round, Failure> {
        self.inner.run()
    }

    /// 最近一轮的结果（轮询或手动）；还没跑过是 `None`。
    pub fn last(&self) -> Option<Result<Round, Failure>> {
        lock(&self.inner.last).clone()
    }

    /// 最近一轮结束的时间（ISO）；还没跑过是 `None`。
    pub fn last_at(&self) -> Option<String> {
        lock(&self.inner.last_at).clone()
    }

    /// 最近一次成功的那轮结束的时间（ISO）；还没成功过是 `None`。
    pub fn last_ok_at(&self) -> Option<String> {
        lock(&self.inner.last_ok_at).clone()
    }

    pub fn client(&self) -> &RelayClient {
        &self.inner.client
    }

    /// 密钥库这一步最近一次没做成的本机原因；最近一轮做成了是 `None`。
    pub fn secrets_problem(&self) -> Option<String> {
        lock(&self.inner.secrets_problem).clone()
    }

    /// 最近一次读到的云端用量；还没读到（或中继答不出）是 `None`。
    pub fn usage(&self) -> Option<Usage> {
        *lock(&self.inner.usage)
    }

    /// 起后台轮询：立即一轮，之后每隔 `poll` 一轮。已经在跑时什么都不做。
    pub fn start(&self) {
        self.spawn(true);
    }

    /// 起后台轮询，但第一轮等满一个 `poll`：调用方刚自己跑完一轮（开启、加入），不必紧接着再跑一遍
    /// ——那一轮既占中继额度，又会和调用方之后的操作并发。
    pub fn start_after_round(&self) {
        self.spawn(false);
    }

    fn spawn(&self, immediately: bool) {
        let mut poller = lock(&self.poller);
        if poller.is_some() {
            return;
        }
        let cancel = Cancel::new();
        let (inner, stop) = (self.inner.clone(), cancel.clone());
        let handle = std::thread::spawn(move || {
            let mut run = immediately;
            loop {
                // 先换上新的等待、再跑这一轮：这一轮当中来的叫醒（不论几次）换来紧接着的一轮，不会丢。
                let wait = Cancel::new();
                *lock(&inner.waiting) = wait.clone();
                if stop.is_cancelled() {
                    break;
                }
                if std::mem::replace(&mut run, true) {
                    let _ = inner.run();
                }
                wait.sleep(inner.poll);
            }
        });
        *poller = Some((cancel, handle));
    }

    /// 不等下一个间隔，现在就来一轮（只叫醒，不等它做完）。正在跑的那轮做完再来；连着叫几次只多跑一轮。没起轮询时
    /// 什么都不做。
    pub fn nudge(&self) {
        lock(&self.inner.waiting).cancel();
    }

    /// 停下轮询：打断等待；正在跑的一轮做完才返回。局域网里的主机不在时一个请求要等满十秒，所以连着主机的直接掐断——
    /// 写的都是不可变对象，下次接着传。
    pub fn stop(&self) {
        let taken = lock(&self.poller).take();
        if let Some((cancel, handle)) = taken {
            cancel.cancel();
            self.inner.client.abort();
            self.nudge();
            let _ = handle.join();
        }
    }
}

impl Drop for DeskConnector {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn run(&self) -> Result<Round, Failure> {
        let mut seen = lock(&self.round);
        let result = self.round(&mut seen).map_err(|f| {
            if self.client.is_lan() {
                explain_lan(f, true)
            } else {
                explain(f)
            }
        });
        *lock(&self.last) = Some(result.clone());
        let now = crate::time::iso(crate::time::now_ms());
        if result.is_ok() {
            *lock(&self.last_ok_at) = Some(now.clone());
        }
        *lock(&self.last_at) = Some(now);
        result
    }

    /// 名册里的电脑名变了就写进本机（`atm_service::sites`）：任务归属按名字显示、按名字指定。
    fn read_names(&self) -> Result<(), Failure> {
        let key = roster_key(&self.space_id)?;
        let mut known = lock(&self.names);
        if self.client.is_lan() {
            // 名册是第一个写进去的：键表里没有它，就是主机上的同步数据丢了。
            let here = self
                .client
                .revision_here(&key)
                .ok_or_else(|| Failure::command("DESK_RELAY_LOST", RELAY_LOST))?;
            if known.revision == Some(here) {
                return Ok(());
            }
        } else if known.at.is_some_and(|at| at.elapsed() < USAGE_EVERY) {
            return Ok(());
        }
        known.at = Some(std::time::Instant::now());
        let Some((plain, revision)) = read_doc(&self.client, &self.keys, &self.space_id, &key)?
        else {
            return Ok(());
        };
        let roster = Roster::parse(
            &serde_json::from_slice(&plain)
                .map_err(|_| SyncError::with(SyncErrorCode::SchemaInvalid, "名册"))?,
        )?;
        let names: BTreeMap<u16, String> = roster
            .sites
            .iter()
            .map(|s| (s.site, s.name.clone()))
            .collect();
        known.sites = names.keys().copied().collect();
        self.service
            .store()
            .write(move |tx| atm_service::sites::store_names(tx, &names))
            .map_err(local)?;
        known.revision = Some(revision);
        Ok(())
    }

    fn round(&self, seen: &mut HashMap<String, u64>) -> Result<Round, Failure> {
        let mut r = Round::default();
        self.adopt()?;
        self.client.refresh(&space_prefix(&self.space_id)?)?;
        self.read_names()?;
        // 先补齐在同步的项目与云端清单（评审 min-r1 R1-3、R1-4）。
        let settled = crate::desk_scope::reconcile(
            &self.service,
            &self.client,
            &self.keys,
            &self.space_id,
            &self.manifests,
        )?;
        (r.subscribed, r.skipped) = (settled.subscribed.len(), settled.skipped.len());
        r.uploaded = self.upload(seen)?;
        r.received = self.pull(seen)?;
        let (applied, failed, touched) = self.apply()?;
        (r.applied, r.failed) = (applied, failed);
        // 项目已经落库：先通知，再做密钥库。密钥库那一步失败（网络、中继）不能吞掉这些通知——已应用的事务下一轮
        // 不会再进待应用队列（评审 R1-6）。
        self.notify(&settled.subscribed, &touched)?;
        r.vault = self.vault()?;
        if !self.client.is_lan() {
            self.refresh_usage();
        }
        r.staged = self
            .service
            .store()
            .read(|tx| {
                tx.query_row(
                    "SELECT count(*) FROM sync_inbox WHERE state <> 'APPLIED'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(local)? as usize;
        r.code = self.code()?;
        Ok(r)
    }

    /// 收走外部工具直接改库留下的标脏（[`lifecycle::adopt`]）。积得多时要写一阵，预算给足；没有就只是一次小的读。
    fn adopt(&self) -> Result<(), Failure> {
        let store = self.service.store();
        let waiting: bool = store
            .read(|tx| lifecycle::outside_edits(tx))
            .map_err(local)?;
        if waiting {
            store
                .submit_with(Duration::from_secs(120), lifecycle::adopt)
                .map_err(local)?
                .wait()
                .map_err(local)?;
        }
        Ok(())
    }

    /// 随任务带过去的代码这一轮。本机不在空间里（正在退出）时什么都不做。
    fn code(&self) -> Result<crate::desk_code::CodeRound, Failure> {
        let me = self
            .service
            .store()
            .read(|tx| atm_service::sites::me(tx))
            .map_err(local)?;
        let Some(me) = me else {
            return Ok(Default::default());
        };
        let relay = crate::relay::Patient::new(&self.client);
        let ctx = crate::desk_code::Ctx {
            service: &self.service,
            relay: &relay,
            keys: &self.keys,
            space_id: &self.space_id,
            me,
            lan: self.client.is_lan(),
        };
        crate::desk_code::round(&ctx, &mut lock(&self.code))
    }

    /// 密钥库这一轮。它自己的服务层错误（密钥库此刻不可用、本机库忙）不挡项目的同步，留到下一轮；中继与协议的
    /// 错误照常作为这一轮的失败。
    fn vault(&self) -> Result<crate::desk_vault::VaultRound, Failure> {
        // 密钥库这一步只拿到自带有界 429 等待重试的句柄（评审 R3-1），等待额度这一轮共用。
        let relay = crate::relay::Patient::new(&self.client);
        let ctx = crate::desk_vault::Ctx {
            service: &self.service,
            relay: &relay,
            keys: &self.keys,
            space_id: &self.space_id,
            from: &self.name,
        };
        let r = crate::desk_vault::round(&ctx, &mut lock(&self.held), &mut lock(&self.progress));
        *lock(&self.secrets_problem) = match &r {
            Err(Failure::Domain(e)) => Some(format!("{}: {}", e.code.as_str(), e.message)),
            _ => None,
        };
        match r {
            Err(Failure::Domain(_)) => Ok(crate::desk_vault::VaultRound::default()),
            other => other,
        }
    }

    /// 隔 [`USAGE_EVERY`] 读一次云端用量：发请求前就记下时刻，读不到也要等满间隔再试。读不到不算这一轮失败，
    /// 留着上一次读到的。
    fn refresh_usage(&self) {
        {
            let mut tried = lock(&self.usage_tried);
            if tried.is_some_and(|at| at.elapsed() < USAGE_EVERY) {
                return;
            }
            *tried = Some(std::time::Instant::now());
        }
        if let Ok(Some(usage)) = self.client.usage() {
            *lock(&self.usage) = Some(usage);
        }
    }

    /// 新订阅的（代码）与应用了远端修改的（项目 ID）项目逐个通知一次；知识库不算。
    fn notify(&self, subscribed: &[String], applied: &BTreeSet<String>) -> Result<(), Failure> {
        let Some(changed) = &self.changed else {
            return Ok(());
        };
        let ids: Vec<String> = applied.iter().filter(|p| !p.is_empty()).cloned().collect();
        let mut codes: BTreeSet<String> = self
            .service
            .store()
            .read(move |tx| {
                let mut st = tx.prepare("SELECT code FROM projects WHERE id = ?1")?;
                let mut out = Vec::new();
                for id in &ids {
                    if let Some(code) = st.query_row([id], |r| r.get::<_, String>(0)).optional()? {
                        out.push(code);
                    }
                }
                Ok::<_, rusqlite::Error>(out)
            })
            .map_err(local)?
            .into_iter()
            .collect();
        codes.extend(subscribed.iter().cloned());
        for code in &codes {
            changed(code);
        }
        Ok(())
    }

    fn scope(&self, project: &str) -> Result<Scope, Failure> {
        if project.is_empty() {
            return Ok(Scope::Kb);
        }
        Ok(Scope::project(&self.keys.project_hash(project))?)
    }

    // ---------- 对象 ----------

    /// 读一个不可变对象的明文；不存在是 `None`。
    fn read_object(&self, key: &str) -> Result<Option<Vec<u8>>, Failure> {
        Ok(read_doc(&self.client, &self.keys, &self.space_id, key)?.map(|(plain, _)| plain))
    }

    /// 写一个不可变对象（CAS 0）。
    fn put_object(&self, key: &str, plain: &[u8]) -> Result<Put, Failure> {
        let sealed = envelope::seal(&self.keys, key, plain, Kind::Immutable)?;
        if outbound::desk_object(&self.client, &sealed)? {
            return Ok(Put::Done);
        }
        match self.read_object(key)? {
            Some(theirs) if theirs == plain => Ok(Put::Done),
            Some(theirs) => Ok(Put::Other(theirs)),
            None => Err(SyncError::new(SyncErrorCode::ObjectIncomplete).into()),
        }
    }

    // ---------- 上传 ----------

    /// 返回标成 UPLOADED 的条数。
    fn upload(&self, seen: &mut HashMap<String, u64>) -> Result<usize, Failure> {
        type Pending = BTreeMap<(String, String), Vec<String>>;
        let pending: Pending = self
            .service
            .store()
            .read(|tx| {
                let mut out = Pending::new();
                let mut st = tx.prepare(
                    "SELECT project_id, stream, tx_json FROM sync_outbox WHERE state = 'PENDING'
                      ORDER BY project_id, stream, q",
                )?;
                let mut rows = st.query([])?;
                while let Some(r) = rows.next()? {
                    out.entry((r.get(0)?, r.get(1)?))
                        .or_default()
                        .push(r.get(2)?);
                }
                Ok::<_, rusqlite::Error>(out)
            })
            .map_err(local)?;
        let mut uploaded = 0;
        for ((project, stream), rows) in pending {
            uploaded += self.upload_stream(&project, &stream, &rows, seen)?;
        }
        Ok(uploaded)
    }

    fn upload_stream(
        &self,
        project: &str,
        stream: &str,
        rows: &[String],
        seen: &mut HashMap<String, u64>,
    ) -> Result<usize, Failure> {
        let s = StreamId::parse(stream)?;
        let scope = self.scope(project)?;
        let mut pending: Vec<TxRecord> = Vec::with_capacity(rows.len());
        for j in rows {
            let (rec, blocks) = outbox::wire(j).map_err(local)?;
            for (k, b) in blocks.iter().enumerate() {
                let k =
                    u32::try_from(k).map_err(|_| SyncError::new(SyncErrorCode::ObjectTooLarge))?;
                let key = record_block_key(&self.space_id, &scope, s, rec.q, k)?;
                match self.put_object(&key, b)? {
                    Put::Done => {}
                    Put::Other(_) => {
                        return Err(Failure::command("DESK_STREAM_TAKEN", STREAM_TAKEN));
                    }
                }
            }
            pending.push(rec);
        }
        let mut uploaded = 0;
        while let Some(first) = pending.first().map(|r| r.q) {
            let (log, bytes) = pack(LogKind::Batch, s, pending.clone(), OBJECT_MAX_PLAINTEXT)?
                .into_iter()
                .next()
                .ok_or_else(|| SyncError::new(SyncErrorCode::SchemaInvalid))?;
            let key = batch_key(&self.space_id, &scope, s, first)?;
            let to = match self.put_object(&key, &bytes)? {
                Put::Done => log.to,
                Put::Other(theirs) => self.already_there(s, first, &pending, &theirs)?,
            };
            let n = self.mark_uploaded(project, stream, first, to)?;
            uploaded += n;
            pending.retain(|r| r.q > to);
            seen.insert(key, to);
        }
        Ok(uploaded)
    }

    /// 409 且内容不同：上一次把批写成了、没来得及标 UPLOADED，之后又有新记录，这次组的批更长。云端那一批只要
    /// 是本机这条流从 `first` 起的一段、逐条与本机相同，就认下它覆盖的部分，返回它的末尾 `q`；否则这条流被别的
    /// 进程写过（只可能是复制过数据目录，换化身重编推迟）。
    fn already_there(
        &self,
        s: StreamId,
        first: u64,
        pending: &[TxRecord],
        theirs: &[u8],
    ) -> Result<u64, Failure> {
        let taken = || Failure::command("DESK_STREAM_TAKEN", STREAM_TAKEN);
        let value: Value = serde_json::from_slice(theirs).map_err(|_| taken())?;
        let log = Log::parse(&value, LogKind::Batch).map_err(|_| taken())?;
        let mine: HashMap<u64, &TxRecord> = pending.iter().map(|r| (r.q, r)).collect();
        let same = log.stream == s
            && log.from == first
            && log
                .txs
                .iter()
                .all(|t| mine.get(&t.q).is_none_or(|m| *m == t));
        if !same {
            return Err(taken());
        }
        Ok(log.to)
    }

    fn mark_uploaded(
        &self,
        project: &str,
        stream: &str,
        from: u64,
        to: u64,
    ) -> Result<usize, Failure> {
        let (p, s) = (project.to_owned(), stream.to_owned());
        let (from, to) = (
            i64::try_from(from).unwrap_or(i64::MAX),
            i64::try_from(to).unwrap_or(i64::MAX),
        );
        self.service
            .store()
            .write(move |tx| {
                tx.execute(
                    "UPDATE sync_outbox SET state = 'UPLOADED'
                      WHERE project_id = ?1 AND stream = ?2 AND q BETWEEN ?3 AND ?4 AND state = 'PENDING'",
                    rusqlite::params![p, s, from, to],
                )
            })
            .map_err(local)
    }

    // ---------- 拉取 ----------

    fn pull(&self, seen: &mut HashMap<String, u64>) -> Result<usize, Failure> {
        let (mine, projects) = self
            .service
            .store()
            .read(|tx| {
                let mine: Option<String> = tx
                    .query_row(
                        "SELECT printf('%04d', site) || '.' || inc FROM sync_space WHERE singleton = 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()?;
                let projects: Vec<String> = tx
                    .prepare(
                        "SELECT project_id FROM sync_scope
                         UNION SELECT project_id FROM sync_projects WHERE state NOT IN ('LEFT', 'DETACHED')
                         ORDER BY 1",
                    )?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok::<_, rusqlite::Error>((mine, projects))
            })
            .map_err(local)?;
        let Some(mine) = mine else {
            return Ok(0);
        };
        let mine = StreamId::parse(&mine)?;
        let mut received = 0;
        for p in projects {
            received += self.pull_project(&p, mine, seen)?;
        }
        Ok(received)
    }

    fn pull_project(
        &self,
        project: &str,
        mine: StreamId,
        seen: &mut HashMap<String, u64>,
    ) -> Result<usize, Failure> {
        let scope = self.scope(project)?;
        let mut streams: BTreeMap<StreamId, Vec<(u64, String)>> = BTreeMap::new();
        for meta in self
            .client
            .list_documents(&log_prefix(&self.space_id, &scope, false, None)?)?
        {
            if let Some(c) = classify(&self.space_id, &meta.key)
                && c.shard.is_none()
                && let DeskKeyKind::Batch(_, s, q0) = c.kind
            {
                streams.entry(s).or_default().push((q0, c.logical_key));
            }
        }
        let mut received = 0;
        {
            let mut known = lock(&self.names);
            if streams.keys().any(|s| !known.sites.contains(&s.site)) {
                known.at = None;
            }
        }
        for (s, mut batches) in streams {
            batches.sort();
            let floor = self.received_q(project, s)?;
            for (i, (q0, key)) in batches.iter().enumerate() {
                let end = batches
                    .get(i + 1)
                    .map(|next| next.0.saturating_sub(1))
                    .or_else(|| seen.get(key).copied());
                if end.is_some_and(|e| e <= floor) {
                    continue;
                }
                // 列出之后被删了（回收推迟，现在不会发生）：下一轮再说。
                let Some(bytes) = self.read_object(key)? else {
                    continue;
                };
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|_| SyncError::with(SyncErrorCode::SchemaInvalid, "批"))?;
                let log = Log::parse(&value, LogKind::Batch)?;
                if log.stream != s || log.from != *q0 {
                    return Err(
                        SyncError::with(SyncErrorCode::SchemaInvalid, "批与键对不上").into(),
                    );
                }
                seen.insert(key.clone(), log.to);
                let mut incoming = Vec::new();
                for rec in log.txs.into_iter().filter(|r| r.q > floor) {
                    let blocks = self.blocks(&scope, s, &rec)?;
                    incoming.push(Incoming { rec, blocks });
                }
                received += self.receive(project, s, incoming, s == mine)?;
            }
        }
        Ok(received)
    }

    /// 这条流到哪一条为止本机已经有了（本机自己的流：写到了哪一条，记在 `applied_q`）。
    fn received_q(&self, project: &str, s: StreamId) -> Result<u64, Failure> {
        let (p, s) = (project.to_owned(), s.to_string());
        let q: Option<i64> = self
            .service
            .store()
            .read(move |tx| {
                tx.query_row(
                    "SELECT max(received_q, applied_q) FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
                    [&p, &s],
                    |r| r.get(0),
                )
                .optional()
            })
            .map_err(local)?;
        Ok(q.and_then(|q| u64::try_from(q).ok()).unwrap_or(0))
    }

    /// 记录引用的外置块（下标 = 块序号 `k`；读不到是 `None`，由 `route` 决定去向）。
    fn blocks(
        &self,
        scope: &Scope,
        s: StreamId,
        rec: &TxRecord,
    ) -> Result<Vec<Option<Vec<u8>>>, Failure> {
        let mut ks: Vec<u32> = Vec::new();
        for op in &rec.ops {
            match &op.kind {
                OpKind::L {
                    body: Body::External { blocks, .. },
                    ..
                }
                | OpKind::A {
                    row: Row::External { blocks, .. },
                    ..
                } => ks.extend(blocks),
                _ => {}
            }
        }
        for ev in &rec.ev {
            if let Some(xs) = ev.get("po").and_then(Value::as_array) {
                ks.extend(
                    xs.iter()
                        .filter_map(|k| k.as_u64().and_then(|k| u32::try_from(k).ok())),
                );
            }
        }
        let Some(max) = ks.iter().max().copied() else {
            return Ok(Vec::new());
        };
        let wanted: HashSet<u32> = ks.into_iter().collect();
        let mut out = Vec::with_capacity(max as usize + 1);
        for k in 0..=max {
            out.push(if wanted.contains(&k) {
                self.read_object(&record_block_key(&self.space_id, scope, s, rec.q, k)?)?
            } else {
                None
            });
        }
        Ok(out)
    }

    /// `own`：本机正在写的那条流上有本机没有的记录，库退回去过。同一个事务里改用一条新的流：本机之后的写入接在它们
    /// 后面的话，还没应用的那几条会被当成早就有了。
    fn receive(
        &self,
        project: &str,
        s: StreamId,
        incoming: Vec<Incoming>,
        own: bool,
    ) -> Result<usize, Failure> {
        if incoming.is_empty() {
            return Ok(0);
        }
        let fresh =
            match own {
                true => Some(Inc::random().ok_or_else(|| {
                    Failure::command("DESK_RANDOM_UNAVAILABLE", "系统随机数不可用")
                })?),
                false => None,
            };
        let (p, old, s) = (project.to_owned(), s.inc, s.to_string());
        self.service
            .store()
            .submit_with(INCOMING_BUDGET, move |tx| {
                if let Some(fresh) = fresh {
                    tx.execute(
                        "UPDATE sync_space SET inc = ?1 WHERE inc = ?2",
                        [fresh.to_string(), old.to_string()],
                    )?;
                }
                let ctx = Ctx::now();
                let mut n = 0;
                for inc in &incoming {
                    if apply::receive(tx, &p, &s, inc, &ctx)? {
                        n += 1;
                    }
                }
                Ok::<_, rusqlite::Error>(n)
            })
            .map_err(local)?
            .wait()
            .map_err(local)
    }

    // ---------- 应用 ----------

    /// `(应用的条数, 出内部错误的条数, 应用过的项目 ID)`。这时从外部改的先收走再应用，与远端改同一单元的那一版照常
    /// 合并，不会被它盖掉。
    fn apply(&self) -> Result<(usize, usize, BTreeSet<String>), Failure> {
        let store = self.service.store();
        let (mut applied, mut broken) = (0, HashSet::new());
        let mut touched = BTreeSet::new();
        loop {
            let queue = store.read(|tx| apply::queue(tx)).map_err(local)?;
            let mut progressed = false;
            for (p, s, q) in queue {
                if broken.contains(&(p.clone(), s.clone(), q)) {
                    continue;
                }
                let (pp, ss) = (p.clone(), s.clone());
                let done = store
                    .submit_with(INCOMING_BUDGET, move |tx| {
                        apply::try_apply(tx, &pp, &ss, q, &Ctx::now())
                    })
                    .and_then(|t| t.wait());
                match done {
                    Ok(Outcome::Applied) => {
                        applied += 1;
                        progressed = true;
                        touched.insert(p);
                    }
                    Ok(Outcome::Staged(_) | Outcome::Skipped) => {}
                    // 从头再来，不接着往下：后面的先应用了，事件就倒了过来，先交接的那份说明会盖过后交接的。
                    Ok(Outcome::OutsideEdit) => {
                        self.adopt()?;
                        progressed = true;
                        break;
                    }
                    Err(e) => {
                        atm_domain::diag::emit(&format!(
                            "atm-sync: change {q} of {s} in project {p} was not written: {e:?}"
                        ));
                        broken.insert((p, s, q));
                    }
                }
            }
            if !progressed {
                return Ok((applied, broken.len(), touched));
            }
        }
    }
}

/// 读机器空间里一个对象的明文与第 0 片的修订号；不存在是 `None`。大小类别按逻辑键判定（[`Kind::of_key`]），
/// 不看对方写的内容。
pub(crate) fn read_doc(
    client: &RelayClient,
    keys: &DeskKeys,
    space_id: &str,
    key: &str,
) -> Result<Option<(Vec<u8>, f64)>, Failure> {
    read_doc_by(|k| client.get_document(k, None), keys, space_id, key)
}

/// [`read_doc`]，每个请求（第 0 片与其余分片）都经 `get` 发出（密钥库的读取在这里就地等限流，见
/// `desk_vault`）。
pub(crate) fn read_doc_by(
    mut get: impl FnMut(&str) -> Result<Option<Document>, RelayError>,
    keys: &DeskKeys,
    space_id: &str,
    key: &str,
) -> Result<Option<(Vec<u8>, f64)>, Failure> {
    let Some(doc) = get(key)? else {
        return Ok(None);
    };
    let kind = Kind::of_key(space_id, key)?;
    let head = envelope::parse_head(doc.data.as_ref().unwrap_or(&Value::Null))?;
    let mut net: Option<RelayError> = None;
    let opened = envelope::open(keys, key, &head, kind, |k| match get(k) {
        Ok(d) => Ok(d.and_then(|d| d.data)),
        Err(e) => {
            net = Some(e);
            Err(SyncError::new(SyncErrorCode::ObjectIncomplete))
        }
    });
    if let Some(e) = net {
        return Err(e.into());
    }
    Ok(Some((opened?, doc.meta.revision)))
}
