//! 机器空间的开启、加入、退出与宿主接线（ADR-019 WI-09、WI-10 的最小实现，用户决定 ATM-D-796）。
//!
//! 场景只有一个：同一个人在第二台电脑上接着干活。
//!
//! ```text
//! enable(中继地址, token, 名字)   本机生成空间与密钥 → 建名册（本机 S0）→ 密钥用 DPAPI 存本机 → 一个写事务里加入空间、
//!                                订阅知识库并把现有条目作为初始事务写进发件表 → 立即同步一轮 → 起轮询 → 返回配对码
//!                                （atmd1:）。项目的订阅、初始事务与云端清单由每一轮开头的补齐做（`desk_scope`）
//! join(配对码, 名字)             解码 → 名册里 CAS 登记本机 → 存密钥 → 加入空间（本机知识库非空就不订阅）→ 补齐（云端
//!                                的项目本机没有就建出来；同 ID 非空、同代码不同 ID 的跳过并列出）→ 立即同步一轮 → 起轮询
//! leave()                       停轮询 → 删范围、项目 LEFT、空间 PAUSED → 删本机的机器空间密钥。本机数据原样保留
//! sync_now() / status()         立即同步一轮 / 状态（不含任何秘密；ACTIVE 却没有密钥时报 DESK_CREDENTIALS_MISSING）
//! enable_with_saved_relay(名字)  设置页的开启：中继地址与 token 复用「手机同步」保存的那一份（WI-11 最小）
//! resume()                      设置页的「继续同步」：解除出站整体暂停（ATM-D-794），按当前内容发布暂停期间的本机修改，
//!                                重叠的修改按合并规则取较新、另一版进冲突记录
//! start() / stop()              宿主：开着同步就起轮询；退出时停
//! ```
//!
//! 局域网直连（ADR-021：主机自己带中继、另一台按地址和码连）的入口在 [`crate::desk_lan`]，与这里共用加入、退出与轮询。
//!
//! 退出之后可以再开启、再加入、再直连（ADR-021）：本机数据与每个条目当初的版本都留着，只清上一个空间的收发记账
//! （`lifecycle::join_space`）；设备号与机器号沿用原来的。
//!
//! 入口全部是 USER_ONLY：先查能力再做任何事。开启、加入、退出、立即同步要 `sync.configure`，重新取配对码要
//! `sync.pairing_create`，状态要 `sync.status`——都是 User 有、Agent 没有的能力（与手机同步共用，没有另立能力）。
//!
//! 密钥在 `<数据目录>/sync/secrets.dpapi.json`（与手机同一个 DPAPI 文件，名字不同：`desk-*`），不进库、日志、状态。
//!
//! 推迟、留接口不实现（ATM-D-796）：同代码不同 ID 的项目合并改号（加入时跳过、在结果里列出）、每次启动的化身与重编、
//! 克隆识别、换钥与撤销（退出时名册里的本机条目不标撤销）、设备文档、恢复整库备份后找回密钥（现在报
//! `DESK_CREDENTIALS_MISSING`）。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use atm_domain::capability::{self, Capability};
use atm_domain::principal::Principal;
use atm_service::write::Service;
use atm_store::sync::lifecycle::{self, Membership};
use atm_sync_protocol::SyncErrorCode;
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::ids::Inc;
use atm_sync_protocol::desk::keys::{roster_key, space_prefix};
use atm_sync_protocol::desk::limits::PROTOCOL_LEVEL;
use atm_sync_protocol::desk::pairing::{self, DeskPairing};
use atm_sync_protocol::desk::roster::{JoinOutcome, JoinRequest, Range, Roster, join_at};
use atm_sync_protocol::encoding::{random_bytes, to_hex};
use serde_json::{Value, json};

use crate::config::{DEFAULT_APP_ID, default_device_name, hostname};
use crate::desk::{Changed, DeskConnector, DeskOptions, Round, read_doc};
use crate::errors::Failure;
use crate::outbound;
use crate::relay::{ClientError, RelayClient, RelayClientOptions};
use crate::secrets::{
    Dpapi, DpapiSecretStore, SecretName, decode_space_secret, encode_space_secret,
};
use crate::snapshot::reader;
use crate::time::{iso, now_ms};
use crate::transport::{Cancel, Transport};

pub struct DeskAdminOptions {
    pub service: Arc<Service>,
    /// `<数据目录>/sync` 下的 DPAPI 文件（[`crate::connector::default_secrets`]）。
    pub secrets: DpapiSecretStore<Dpapi>,
    pub transport: Arc<dyn Transport>,
    pub app_version: String,
    /// 本机在名册里的名字；省略时取主机名。
    pub device_name: Option<String>,
    /// 轮询间隔；省略时 `POLL`。
    pub poll: Option<Duration>,
    /// 当局域网主机时听哪个地址；省略时是全部网卡（用例只听回环）。
    pub listen: Option<std::net::IpAddr>,
}

/// 机器空间的密钥与中继（只在内存里）。
pub(crate) struct Creds {
    pub relay_url: String,
    pub token: String,
    pub space_id: String,
    pub secret: String,
    /// 局域网直连时：本机是不是主机。
    pub lan: Option<bool>,
}

/// 多台电脑同步的管理入口。丢弃时停下轮询与主机的中继。方法都在 [`Desk`] 上。
pub struct DeskAdmin(Arc<Desk>);

/// [`DeskAdmin`] 的内容；主机的后台线程（[`crate::desk_lan`]）也拿着它。
pub struct Desk {
    pub(crate) o: DeskAdminOptions,
    /// 设置页的操作串行。
    pub(crate) admin: Mutex<()>,
    pub(crate) connector: Mutex<Option<Arc<DeskConnector>>>,
    /// 交给连接器的「项目被同步改过了」通知（[`Desk::on_change`]）。
    changed: Mutex<Option<Changed>>,
    /// 本机当主机时开着的中继。
    pub(crate) hosting: Mutex<Option<crate::desk_lan::Hosting>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn local<E: std::fmt::Debug>(e: E) -> Failure {
    Failure::Other(format!("本机库读写失败：{e:?}"))
}

pub(crate) fn fail(code: &str, message: &str) -> Failure {
    Failure::command(code, message)
}

/// 按密钥建一个中继客户端；`make` 决定是哪一种（自建中继、局域网主机）。
pub(crate) fn client(
    make: impl FnOnce(RelayClientOptions) -> Result<RelayClient, ClientError>,
    c: &Creds,
    transport: Arc<dyn Transport>,
    timeout: Option<Duration>,
    lifetime: Option<Cancel>,
) -> Result<RelayClient, Failure> {
    make(RelayClientOptions {
        base_url: c.relay_url.clone(),
        app_id: DEFAULT_APP_ID.to_owned(),
        token: c.token.clone(),
        transport,
        timeout,
        lifetime,
    })
    .map_err(|e| match e {
        ClientError::Url(e) => Failure::Protocol(e),
        ClientError::Relay(e) => Failure::Relay(e),
    })
}

/// 名册里的名字：1～32 个字符、两端无空白。
fn machine_name(name: Option<&str>) -> String {
    let raw = name.map_or_else(|| default_device_name(&hostname()), str::to_owned);
    let clipped: String = raw.trim().chars().take(32).collect();
    clipped.trim().to_owned()
}

impl DeskAdmin {
    pub fn new(o: DeskAdminOptions) -> DeskAdmin {
        let service = o.service.clone();
        let desk = Arc::new(Desk {
            o,
            admin: Mutex::new(()),
            connector: Mutex::new(None),
            changed: Mutex::new(None),
            hosting: Mutex::new(None),
        });
        // 有写入要马上让另一台看到（交出任务、收工）：叫醒轮询。没开同步时没有连接器，什么都不做。
        let weak = Arc::downgrade(&desk);
        service.on_sync_soon(Some(Arc::new(move || {
            let connector = weak.upgrade().and_then(|d| lock(&d.connector).clone());
            if let Some(c) = connector {
                c.nudge();
            }
        })));
        DeskAdmin(desk)
    }
}

impl std::ops::Deref for DeskAdmin {
    type Target = Arc<Desk>;

    fn deref(&self) -> &Arc<Desk> {
        &self.0
    }
}

impl Desk {
    /// 宿主接线：同步改了哪个项目就告诉谁（手机同步的快照去抖，评审 min-r1 R1-13）。在 [`start`](Self::start)
    /// 之前调用；之后才建出的连接器（开启、加入）同样带上。
    pub fn on_change(&self, changed: Changed) {
        *lock(&self.changed) = Some(changed);
    }

    /// `site`：本机的机器号，加入之前是 `None`。
    pub(crate) fn client_of(&self, c: &Creds, site: Option<u16>) -> Result<RelayClient, Failure> {
        match c.lan {
            Some(_) => self.lan_client(c, site),
            None => client(RelayClient::new, c, self.o.transport.clone(), None, None),
        }
    }

    fn creds(&self) -> Option<Creds> {
        if let Some(link) = self.lan_link() {
            return Some(Creds::of_lan(&link));
        }
        let s = &self.o.secrets;
        let relay_url = s.read(SecretName::DeskRelayUrl)?;
        let token = s.read(SecretName::DeskRelayToken)?;
        let stored = s.read(SecretName::DeskSpaceSecret)?;
        let (space_id, _) = stored.split_once(':')?;
        let secret = decode_space_secret(Some(&stored), Some(space_id))?;
        Some(Creds {
            relay_url,
            token,
            space_id: space_id.to_owned(),
            secret,
            lan: None,
        })
    }

    fn save_creds(&self, c: &Creds) -> Result<(), Failure> {
        let s = &self.o.secrets;
        let err = |e: crate::secrets::SecretError| fail(e.reason(), &e.to_string());
        // 直连没连成留下的那一项：它在就以它为准（[`Self::creds`]）。
        s.remove(SecretName::DeskLan).map_err(err)?;
        s.write(SecretName::DeskRelayUrl, &c.relay_url)
            .map_err(err)?;
        s.write(SecretName::DeskRelayToken, &c.token).map_err(err)?;
        s.write(
            SecretName::DeskSpaceSecret,
            &encode_space_secret(&c.space_id, &c.secret),
        )
        .map_err(err)
    }

    pub(crate) fn membership(&self) -> Result<Option<(String, u16, String)>, Failure> {
        self.o
            .service
            .store()
            .read(lifecycle::membership)
            .map_err(local)
    }

    /// 开着同步：本机在空间里（ACTIVE）且密钥读得出来。ACTIVE 却读不出密钥（例如恢复了一份开着同步的整库备份，
    /// 密钥文件没跟着回来）报 `DESK_CREDENTIALS_MISSING`，不当作没开（评审 min-r1 R1-7；恢复路径归以后的重新加入）。
    pub(crate) fn active(&self) -> Result<Option<Creds>, Failure> {
        match self.membership()? {
            Some((_, _, state)) if state == "ACTIVE" => self.creds().map(Some).ok_or_else(|| {
                fail(
                    "DESK_CREDENTIALS_MISSING",
                    "这台电脑在同步空间里，但本机找不到同步密钥（可能恢复过整库备份）：暂时无法同步",
                )
            }),
            _ => Ok(None),
        }
    }

    pub(crate) fn connector(&self, c: &Creds) -> Result<Arc<DeskConnector>, Failure> {
        let client = self.client_of(c, self.active_site()?)?;
        let mut slot = lock(&self.connector);
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let made = Arc::new(DeskConnector::new(DeskOptions {
            service: self.o.service.clone(),
            client,
            space_id: c.space_id.clone(),
            keys: DeskKeys::derive(&c.secret)?,
            poll: self.o.poll,
            changed: lock(&self.changed).clone(),
            name: Some(machine_name(self.o.device_name.as_deref())),
        }));
        *slot = Some(made.clone());
        Ok(made)
    }

    // ---------- 宿主 ----------

    /// 宿主启动时调用：本机是主机就先起中继；开着同步就起轮询。返回轮询起了没有。
    pub fn start(self: &Arc<Self>) -> Result<bool, Failure> {
        let _admin = lock(&self.admin);
        if lock(&self.hosting).is_none()
            && let Some(link) = self.lan_link().filter(|l| l.is_host())
        {
            self.open_host(&link)?;
        }
        let Some(c) = self.active()? else {
            return Ok(false);
        };
        self.connector(&c)?.start();
        Ok(true)
    }

    /// 宿主退出、或退出同步时：停轮询（等在途的一轮做完），再停主机的中继。
    pub fn stop(&self) {
        self.stop_tending();
        let taken = lock(&self.connector).take();
        if let Some(c) = taken {
            c.stop();
        }
        self.close_host();
    }

    // ---------- 入口（USER_ONLY） ----------

    /// 开启同步：本机建一个新空间，把全部 ACTIVE 项目与知识库发布上去，返回给第二台电脑用的配对码。
    pub fn enable(
        &self,
        principal: &Principal,
        relay_url: &str,
        token: &str,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        capability::require(principal, Capability::SyncPairingCreate)?;
        let _admin = lock(&self.admin);
        self.refuse_if_member()?;
        self.secrets_writable()?;
        let (space_id, secret) = atm_sync_protocol::pairing::generate_space()
            .ok_or_else(|| fail("DESK_RANDOM_UNAVAILABLE", "系统随机数不可用"))?;
        let mut creds = Creds {
            relay_url: relay_url.to_owned(),
            token: token.to_owned(),
            space_id,
            secret,
            lan: None,
        };
        let client = self.client_of(&creds, None)?;
        creds.relay_url = client.base_url().to_owned();
        let keys = DeskKeys::derive(&creds.secret)?;
        let me = self.new_member(name)?;
        let (past, used) = self.past()?;
        let (roster, site) = Roster::create_at(me.clone(), past.unwrap_or(0), used)?;
        if !self.write_roster(&client, &keys, &creds.space_id, &roster, 0.0)? {
            return Err(fail("DESK_SPACE_TAKEN", "云端已有同一个空间，请重试"));
        }
        self.save_creds(&creds)?;
        let entered = self.enter(&creds, &keys, &me, site, true)?;
        let mut out = self.pairing_value(&creds, &me.name)?;
        for name in ["site", "projects", "round"] {
            out[name] = entered[name].clone();
        }
        Ok(out)
    }

    /// 设置页的「开启同步」：中继地址与 token 复用「手机同步」里保存的那一份（同一个中继、同一个应用 ID 下的
    /// 不同空间），不另设一套配置。手机同步还没保存中继时报 `DESK_RELAY_MISSING`。
    pub fn enable_with_saved_relay(
        &self,
        principal: &Principal,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let (relay_url, token) = self.saved_relay(principal)?.ok_or_else(|| {
            fail(
                "DESK_RELAY_MISSING",
                "先在「手机同步」里保存中继地址和 token，再开启多台电脑同步",
            )
        })?;
        self.enable(principal, &relay_url, &token, name)
    }

    /// 「继续同步」：解除出站整体暂停（ATM-D-794），把暂停期间积下的本机修改按当前内容作为新修改发出，再立即同步
    /// 一轮（`atm_store::sync::lifecycle::release_paused`）。与另一台电脑重叠的修改交给现有的合并规则：取较新的
    /// 那一版，另一版进 `sync_conflicts`（ATM-D-796「冲突罕见，按已实现的取较新加冲突记录即可」；第 3 轮评审后重新
    /// 评估，取代之前的预拉取与恢复）。
    ///
    /// 本机在空间里却读不出同步密钥时直接拒绝（`DESK_CREDENTIALS_MISSING`），暂停原样保留（评审 R2-3）。已经退出的
    /// 只清掉暂停记录。
    pub fn resume(&self, principal: &Principal) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let connector = match self.active()? {
            Some(c) => Some(self.connector(&c)?),
            None => None,
        };
        let member = connector.is_some();
        let republished = self
            .o
            .service
            .store()
            .write(move |tx| lifecycle::release_paused(tx, member))
            .map_err(local)?;
        let round = connector.map(|c| c.sync_now());
        Ok(json!({
            "republished": republished,
            "paused": self.o.service.sync_paused(&reader())?,
            "round": round.as_ref().map(round_value),
        }))
    }

    /// 重新取一份配对码（旧的过期了）。
    pub fn pairing_code(
        &self,
        principal: &Principal,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncPairingCreate)?;
        let _admin = lock(&self.admin);
        let c = self
            .active()?
            .ok_or_else(|| fail("DESK_NOT_ENABLED", "这台电脑还没有开启多台电脑同步"))?;
        if c.lan.is_some() {
            return Err(fail(
                "DESK_LAN_LINK",
                "局域网直连不用配对码：在主机上看地址和那 20 位码",
            ));
        }
        self.pairing_value(&c, &machine_name(name.or(self.o.device_name.as_deref())))
    }

    /// 第二台电脑加入：登记进名册，订阅云端的项目（本机没有的建出来），立即拉取一轮。
    pub fn join(
        &self,
        principal: &Principal,
        code: &str,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let p = pairing::decode(code, u64::try_from(now_ms()).unwrap_or(0))?;
        self.refuse_if_member()?;
        self.secrets_writable()?;
        let mut creds = Creds {
            relay_url: p.relay_url.clone(),
            token: p.relay_token.clone(),
            space_id: p.space_id.clone(),
            secret: p.space_secret.clone(),
            lan: None,
        };
        let client = self.client_of(&creds, None)?;
        creds.relay_url = client.base_url().to_owned();
        let keys = DeskKeys::derive(&p.space_secret)?;
        // 登记之前先把这次加入的身份存下来：名册写成了、应答却丢了时，重试用同一个身份，名册认出是同一台
        // （评审 min-WI11-r1 R1-2）。加入完成后清掉。
        let me = self.pending_member(&p.space_id, name)?;
        let (site, _) = self.register(&client, &keys, &p.space_id, me.clone(), false, None)?;
        self.save_creds(&creds)?;
        self.enter(&creds, &keys, &me, site, false)
    }

    /// 名册与密钥都落定之后：加入空间，补齐项目，立即同步一轮，起轮询。
    ///
    /// `publisher`（建名册的那台）发布本机的全部 ACTIVE 项目与知识库；后加入的只接上以前同步过的，本机别的项目一律
    /// 只留在本机。
    pub(crate) fn enter(
        &self,
        creds: &Creds,
        keys: &DeskKeys,
        me: &JoinRequest,
        site: u16,
        publisher: bool,
    ) -> Result<Value, Failure> {
        let membership = Membership {
            space_id: creds.space_id.clone(),
            device_id: me.dev.clone(),
            site,
            inc: me.inc.to_string(),
        };
        let held = keys.clone();
        let kb_skipped: bool = self
            .o
            .service
            .store()
            .submit_with(Duration::from_secs(120), move |tx| {
                let kb_synced = lifecycle::join_space(tx, &membership)?;
                crate::desk_vault::restart(tx)?;
                if !publisher {
                    // 本机原有的项目一律只留在本机（评审 min-r2 重新评估）：同一个事务，之后任何一轮都不会发布它们。
                    crate::desk_scope::detach_existing(tx, &held)?;
                    // 本机知识库已有条目：不订阅，免得首次拉取盖掉本机没同步过的修改（评审 min-r1 R1-2）。
                    let here: bool =
                        tx.query_row("SELECT EXISTS (SELECT 1 FROM knowledge_entries)", [], |r| {
                            r.get(0)
                        })?;
                    if here && !kb_synced {
                        crate::desk_scope::detach(tx, "", "kb")?;
                        return Ok(true);
                    }
                }
                lifecycle::subscribe(tx, "", "kb", None)?;
                lifecycle::publish_existing(tx, "")?;
                Ok::<_, rusqlite::Error>(false)
            })
            .map_err(local)?
            .wait()
            .map_err(local)?;
        // 本机已经记下自己在空间里：未完成的登记身份用不着了（清不掉也不影响，下次加入会被「已加入」挡住）。
        let _ = self.o.secrets.remove(SecretName::DeskPendingJoin);
        // 项目的订阅、初始事务与云端清单都由每一轮开头的补齐做（`desk_scope`）：这里失败了，下一轮接着补。加入时先单独
        // 补一次，好列出跳过了哪些。
        let connector = self.connector(creds)?;
        let settled = if publisher {
            Ok(Default::default())
        } else {
            connector
                .client()
                .refresh(&space_prefix(&creds.space_id)?)
                .map_err(Failure::from)
                .and_then(|()| {
                    crate::desk_scope::reconcile_joined(
                        &self.o.service,
                        connector.client(),
                        keys,
                        &creds.space_id,
                    )
                })
        };
        let round = connector.sync_now();
        connector.start_after_round();
        let mut skipped: Vec<Value> = settled?
            .skipped
            .iter()
            .map(|(code, why)| json!({ "code": code, "reason": why }))
            .collect();
        if kb_skipped {
            skipped.push(json!({ "code": "", "reason": crate::desk_scope::KB_NOT_EMPTY }));
        }
        Ok(json!({
            "spaceId": creds.space_id,
            "site": site,
            "projects": self.subscribed()?,
            "skipped": skipped,
            "round": round_value(&round),
        }))
    }

    /// 退出同步（主机还在等另一台时就是停止托管）：本机数据保留，只是不再同步；之后可以再开启。
    pub fn leave(&self, principal: &Principal) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let member = self.membership()?.is_some();
        if !member && self.lan_link().is_none() {
            return Err(fail("DESK_NOT_ENABLED", "这台电脑没有加入多台电脑同步"));
        }
        // 退出提交之后就没有入口再清密钥了：文件读不出来时先停下，什么都不改（评审 sync-tail R2-1）。
        self.secrets_file_ok()?;
        self.stop();
        self.o
            .service
            .store()
            .write(|tx| {
                atm_service::sites::store_names(tx, &Default::default())?;
                atm_service::sites::store_skipped(tx, &Default::default())?;
                lifecycle::leave(tx)
            })
            .map_err(local)?;
        self.o.service.drop_outgoing_code();
        let s = &self.o.secrets;
        for name in [
            SecretName::DeskRelayUrl,
            SecretName::DeskRelayToken,
            SecretName::DeskSpaceSecret,
            SecretName::DeskPendingJoin,
            SecretName::DeskLan,
        ] {
            s.remove(name)
                .map_err(|e| fail(e.reason(), &e.to_string()))?;
        }
        self.remove_relay();
        Ok(json!({ "left": true }))
    }

    /// 立即同步一轮（设置页「立即同步」）。与开启、加入、退出用同一把管理锁：退出返回时，界面发起的同步都已
    /// 结束（后台轮询由退出自己停下并等完，评审 min-WI11-r1 R1-3）。
    pub fn sync_now(&self, principal: &Principal) -> Result<Round, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let c = self
            .active()?
            .ok_or_else(|| fail("DESK_NOT_ENABLED", "这台电脑还没有开启多台电脑同步"))?;
        self.connector(&c)?.sync_now()
    }

    /// 状态：是否开着、空间与机器号、各项目、待上传与暂存的条数、出站是否暂停、最近一轮；连的是哪一种（`link`：`lan` /
    /// `relay`）、主机的地址与端口、别的电脑叫什么、最近一次什么时候在；`skipped` 是没接上的项目与知识库。不含任何秘密。
    pub fn status(&self, principal: &Principal) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncStatus)?;
        let membership = self.membership()?;
        let (enabled, problem) = match self.active() {
            Ok(c) => (c.is_some(), None),
            Err(Failure::Command { code, message }) => {
                (false, Some(json!({ "code": code, "message": message })))
            }
            Err(e) => return Err(e),
        };
        let me = membership.as_ref().filter(|m| m.2 == "ACTIVE").map(|m| m.1);
        let (projects, pending, staged, names, skipped) = self
            .o
            .service
            .store()
            .read(|tx| {
                let projects = tx
                    .prepare(
                        "SELECT coalesce(p.code, ''), s.state FROM sync_projects s
                           LEFT JOIN projects p ON p.id = s.project_id ORDER BY 1",
                    )?
                    .query_map([], |r| {
                        Ok(json!({ "code": r.get::<_, String>(0)?, "state": r.get::<_, String>(1)? }))
                    })?
                    .collect::<rusqlite::Result<Vec<Value>>>()?;
                let count = |sql: &str| tx.query_row(sql, [], |r| r.get::<_, i64>(0));
                // 主机不在时补齐不跑，新建的项目进不了发件表：一个算一处，免得看着像都传完了。
                let untracked = if me.is_some() {
                    count(&format!(
                        "SELECT count(*) FROM projects WHERE {}",
                        crate::desk_scope::UNTRACKED
                    ))?
                } else {
                    0
                };
                let mut skipped: Vec<Value> = atm_service::sites::skipped(tx)?
                    .into_iter()
                    .map(|code| json!({ "code": code, "reason": crate::desk_scope::SAME_CODE_OTHER_ID }))
                    .collect();
                if me.is_some()
                    && count("SELECT count(*) FROM sync_projects WHERE project_id = '' AND state = 'DETACHED'")? > 0
                {
                    skipped.push(json!({ "code": "", "reason": crate::desk_scope::KB_NOT_EMPTY }));
                }
                Ok::<_, rusqlite::Error>((
                    projects,
                    untracked + count("SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'")?,
                    count("SELECT count(*) FROM sync_inbox WHERE state = 'STAGED'")?,
                    atm_service::sites::names(tx)?,
                    skipped,
                ))
            })
            .map_err(local)?;
        // 没送到的代码也算：待上传为 0 就是都到那边了，可以关机（ADR-021）。
        let pending = pending + self.o.service.code_waiting()?.len() as i64;
        let (last, last_at, usage, secrets_problem) = lock(&self.connector)
            .as_ref()
            .map_or((None, None, None, None), |c| {
                (c.last(), c.last_at(), c.usage(), c.secrets_problem())
            });
        let peers: Vec<Value> = names
            .iter()
            .filter(|(site, _)| me.is_some_and(|me| me != **site))
            .map(|(site, name)| {
                json!({ "site": site, "name": name, "lastSeen": self.last_seen(*site) })
            })
            .collect();
        let (lan, hosting_problem) = self.lan_status(enabled);
        let mut out = json!({
            "enabled": enabled,
            "problem": problem.or(hosting_problem),
            "name": me
                .and_then(|me| names.get(&me).cloned())
                .unwrap_or_else(|| machine_name(self.o.device_name.as_deref())),
            "relayReady": self.saved_relay(principal)?.is_some(),
            "spaceId": membership.as_ref().map(|m| &m.0),
            "site": membership.as_ref().map(|m| m.1),
            "state": membership.as_ref().map(|m| &m.2),
            "projects": projects,
            "skipped": skipped,
            "pendingUpload": pending,
            "staged": staged,
            "paused": self.o.service.sync_paused(&reader())?,
            "polling": lock(&self.connector).is_some(),
            "last": last.map(|r| round_value(&r)),
            "lastAt": last_at,
            // 本机最近读到的云端用量；上限只有中继给出时才有（设置页到 80% 提示提高中继的上限，ADR-019 WI-14）。
            "cloud": usage.map(|u| json!({
                "documents": u.documents,
                "bytes": u.bytes,
                "maxDocuments": u.max_documents,
                "maxBytes": u.max_bytes,
            })),
            // 密钥库随同步一起走（ATM-D-797）：开着同步、宿主有密钥库时是已同步的条目数与待传数。
            "vault": if enabled {
                let mut v = crate::desk_vault::summary(&self.o.service);
                if let (Value::Object(m), Some(p)) = (&mut v, secrets_problem) {
                    m.insert("problem".into(), Value::String(p));
                }
                v
            } else {
                Value::Null
            },
            "peers": peers,
        });
        if let (Value::Object(out), Value::Object(lan)) = (&mut out, lan) {
            out.extend(lan);
        }
        Ok(out)
    }

    // ---------- 内部 ----------

    /// 「手机同步」保存的中继地址与 token（都在时）。token 只在内存里经过，不进状态。
    fn saved_relay(&self, principal: &Principal) -> Result<Option<(String, String)>, Failure> {
        let url = self
            .o
            .service
            .sync_ledger(principal)?
            .and_then(|l| l.relay_url)
            .filter(|u| !u.trim().is_empty());
        Ok(url.zip(self.o.secrets.read(SecretName::RelayToken)))
    }

    pub(crate) fn refuse_if_member(&self) -> Result<(), Failure> {
        if self.active_site()?.is_some() {
            return Err(fail(
                "DESK_ALREADY_JOINED",
                "这台电脑已经在多台电脑同步里了：要换一种连法，先退出同步",
            ));
        }
        if self.lan_link().is_some_and(|l| l.is_host()) {
            return Err(fail(
                "DESK_HOSTING",
                "这台电脑正等着另一台连过来：要改成连到别处，先停止",
            ));
        }
        Ok(())
    }

    /// 开启、加入在动中继之前的预检：DPAPI 可用，且密钥文件能通过严格读取（评审 sync-tail R2-1）。
    pub(crate) fn secrets_writable(&self) -> Result<(), Failure> {
        match self.o.secrets.unavailable_reason() {
            Some(reason) => Err(fail("SECRET_STORE_UNAVAILABLE", reason)),
            None => self.secrets_file_ok(),
        }
    }

    /// 密钥文件能通过严格读取（删除不需要 DPAPI，所以退出只查这一项）。
    fn secrets_file_ok(&self) -> Result<(), Failure> {
        self.o
            .secrets
            .check_file()
            .map_err(|e| fail(e.reason(), &e.to_string()))
    }

    /// 加入同一个空间的未完成登记：有就沿用设备号、化身与加入时间（名字取这一次的），没有（或是别的空间的）就新建并
    /// 先存下来。
    pub(crate) fn pending_member(
        &self,
        space_id: &str,
        name: Option<&str>,
    ) -> Result<JoinRequest, Failure> {
        let s = &self.o.secrets;
        if let Some(saved) = s.read(SecretName::DeskPendingJoin)
            && let Ok(v) = serde_json::from_str::<Value>(&saved)
            && v["space"] == space_id
            && let (Some(dev), Some(inc), Some(joined)) = (
                v["dev"].as_str(),
                v["inc"].as_str().and_then(|i| Inc::parse(i).ok()),
                v["joined"].as_str(),
            )
        {
            // 名字取这一次的：上次若被明确拒绝为重名，用户改了电脑名再加入就该用新名字（评审 R2-4）。应答丢失的
            // 那种重试，名册按设备号认出是同一台，名字不参与判断。
            let mut me = self.new_member(name)?;
            me.dev = dev.to_owned();
            me.inc = inc;
            me.joined = joined.to_owned();
            return Ok(me);
        }
        let me = self.new_member(name)?;
        let saved = json!({
            "space": space_id,
            "dev": me.dev,
            "inc": me.inc.to_string(),
            "joined": me.joined,
        });
        s.write(SecretName::DeskPendingJoin, &saved.to_string())
            .map_err(|e| fail(e.reason(), &e.to_string()))?;
        Ok(me)
    }

    fn new_member(&self, name: Option<&str>) -> Result<JoinRequest, Failure> {
        let random = || fail("DESK_RANDOM_UNAVAILABLE", "系统随机数不可用");
        // 退出过的沿用原来的设备号。
        let past = self
            .o
            .service
            .store()
            .read(lifecycle::past)
            .map_err(local)?;
        let dev = match past {
            Some((dev, _)) => dev,
            None => format!("pc-{}", to_hex(&random_bytes::<6>().ok_or_else(random)?)),
        };
        let inc = Inc::random().ok_or_else(random)?;
        let app: String = self.o.app_version.chars().take(32).collect();
        Ok(JoinRequest {
            dev,
            name: machine_name(name.or(self.o.device_name.as_deref())),
            app,
            inc,
            joined: iso(now_ms()),
            program: Range::new(PROTOCOL_LEVEL, PROTOCOL_LEVEL)?,
        })
    }

    /// 名册里 CAS 登记本机，返回 `(分到的机器号, 名册是不是本机建的)`。退出过的机器尽量拿回原来的号。
    ///
    /// `rename`：名字与别的电脑相同时自动加编号（用户没有自己起名时）。`create`：还没有名册就建一份，
    /// `(本机的机器号, 用过的号都小于它)`（局域网直连里由连过来的那台建）。
    pub(crate) fn register(
        &self,
        client: &RelayClient,
        keys: &DeskKeys,
        space_id: &str,
        mut req: JoinRequest,
        rename: bool,
        create: Option<(u16, u32)>,
    ) -> Result<(u16, bool), Failure> {
        let key = roster_key(space_id)?;
        let prefer = self.past()?.0;
        let base = req.name.clone();
        for _ in 0..5 {
            let Some((plain, revision)) = read_doc(client, keys, space_id, &key)? else {
                let Some((site, used)) = create else {
                    return Err(fail(
                        "DESK_SPACE_NOT_FOUND",
                        "云端没有这个同步空间：配对码可能已失效",
                    ));
                };
                let (roster, site) = Roster::create_at(req.clone(), site, used)?;
                if self.write_roster(client, keys, space_id, &roster, 0.0)? {
                    return Ok((site, true));
                }
                continue;
            };
            let value: Value = serde_json::from_slice(&plain)
                .map_err(|_| fail("DESK_ROSTER_INVALID", "云端的机器名册读不懂"))?;
            let roster = Roster::parse(&value)?;
            let mut n = 1;
            let (next, site) = loop {
                match join_at(&roster, req.clone(), prefer)? {
                    JoinOutcome::Joined { roster, site } => break (roster, site),
                    JoinOutcome::AlreadyMember { site } => {
                        // 上一次建好了名册、应答丢了：仍然算本机建的，项目照样由本机发布。
                        let mine = roster.sites.first().is_some_and(|s| s.dev == req.dev);
                        return Ok((site, mine));
                    }
                    JoinOutcome::NameTaken if rename && n < 10 => {
                        n += 1;
                        let short: String = base.chars().take(29).collect();
                        req.name = format!("{} {n}", short.trim_end());
                    }
                    JoinOutcome::NameTaken => {
                        return Err(fail(
                            "DESK_NAME_TAKEN",
                            "同步空间里已有同名的电脑：换一个名字再加入",
                        ));
                    }
                    JoinOutcome::LevelIncompatible { .. } => {
                        return Err(fail(
                            "DESK_LEVEL_INCOMPATIBLE",
                            "两台电脑的 ATM 版本不兼容：先把版本较旧的那台升级",
                        ));
                    }
                }
            };
            if self.write_roster(client, keys, space_id, &next, revision)? {
                return Ok((site, false));
            }
        }
        Err(fail("DESK_ROSTER_BUSY", "云端的机器名册一直在变：稍后再试"))
    }

    /// 写名册（CAS）；修订号对不上是 `false`。
    fn write_roster(
        &self,
        client: &RelayClient,
        keys: &DeskKeys,
        space_id: &str,
        roster: &Roster,
        revision: f64,
    ) -> Result<bool, Failure> {
        let key = roster_key(space_id)?;
        let sealed = envelope::seal(keys, &key, &roster.to_plaintext()?, Kind::Mutable)?;
        outbound::desk_roster(client, &sealed, revision)
    }

    /// 本机在同步的项目代码。
    fn subscribed(&self) -> Result<Vec<String>, Failure> {
        self.o
            .service
            .store()
            .read(|tx| {
                tx.prepare(
                    "SELECT p.code FROM sync_projects s JOIN projects p ON p.id = s.project_id
                      WHERE s.state = 'ACTIVE' ORDER BY p.code",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
            })
            .map_err(local)
    }

    fn pairing_value(&self, c: &Creds, host_name: &str) -> Result<Value, Failure> {
        let expires = pairing::expiry_from(u64::try_from(now_ms()).unwrap_or(0));
        let code = pairing::encode(&DeskPairing {
            relay_url: c.relay_url.clone(),
            app_id: DEFAULT_APP_ID.to_owned(),
            relay_token: c.token.clone(),
            space_id: c.space_id.clone(),
            space_secret: c.secret.clone(),
            host_name: host_name.to_owned(),
            expires_at_ms: expires,
        })?;
        Ok(json!({
            "spaceId": c.space_id,
            "pairingCode": code,
            "expiresAt": iso(i64::try_from(expires).unwrap_or(i64::MAX)),
        }))
    }
}

impl Drop for DeskAdmin {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 一轮的结果给设置页的形状（失败时带 `code` 与本地文案）。
pub fn round_value(r: &Result<Round, Failure>) -> Value {
    match r {
        Ok(r) => json!({
            "ok": true,
            "uploaded": r.uploaded,
            "received": r.received,
            "applied": r.applied,
            "staged": r.staged,
            "failed": r.failed,
            "paused": r.paused,
        }),
        Err(e) => {
            let (_, code, message) = public_error(e);
            json!({ "ok": false, "error": message, "code": code })
        }
    }
}

/// 电脑之间的配对码认不出时给人看的话。
pub const DESK_PAIRING_INVALID: &str = "配对码无法识别，请完整粘贴另一台电脑上的配对码";

/// 设置页看到的 `(HTTP 状态, 码, 一句话)`。服务错误（能力不够等）由调用方按服务错误回，不经这里。
///
/// 码：连接器与入口自己的 `DESK_*`、协议层的（配对码无效、过期……）原样；中继的错误统一成 `DESK_RELAY_FAILED`
/// （云端满了是 `DESK_QUOTA_FULL`），一句话只有本地文案（[`crate::errors::describe`]，不含中继原文与密钥）。
pub fn public_error(f: &Failure) -> (u16, String, String) {
    let f = crate::desk::explain(f.clone());
    let message = f.to_string();
    match &f {
        Failure::Command { code, .. } if code == "DESK_QUOTA_FULL" => (507, code.clone(), message),
        Failure::Command { code, .. } | Failure::Dispatch { code, .. } => {
            (409, code.clone(), message)
        }
        // 协议层的「配对码无法识别」是手机上的说法（扫码）；电脑上是粘贴另一台电脑的码。
        Failure::Protocol(e) if e.code == SyncErrorCode::PairingCodeInvalid => (
            400,
            e.code.as_str().to_owned(),
            DESK_PAIRING_INVALID.to_owned(),
        ),
        Failure::Protocol(e) => (400, e.code.as_str().to_owned(), message),
        Failure::Relay(_) => (502, "DESK_RELAY_FAILED".to_owned(), message),
        Failure::Domain(e) => (e.code.http_status(), e.code.as_str().to_owned(), message),
        Failure::Other(_) => (500, "DESK_FAILED".to_owned(), message),
    }
}
