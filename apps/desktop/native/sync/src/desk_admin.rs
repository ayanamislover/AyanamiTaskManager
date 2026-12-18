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
//! 入口全部是 USER_ONLY：先查能力再做任何事。开启、加入、退出、立即同步要 `sync.configure`，重新取配对码要
//! `sync.pairing_create`，状态要 `sync.status`——都是 User 有、Agent 没有的能力（与手机同步共用，没有另立能力）。
//!
//! 密钥在 `<数据目录>/sync/secrets.dpapi.json`（与手机同一个 DPAPI 文件，名字不同：`desk-*`），不进库、日志、状态。
//!
//! 推迟、留接口不实现（ATM-D-796）：同代码不同 ID 的项目合并改号（加入时跳过、在结果里列出）、退出后重新加入的
//! 对账（现在拒绝：`DESK_REJOIN_UNSUPPORTED`）、每次启动的化身与重编、克隆识别、换钥与撤销（退出时名册里的本机
//! 条目不标撤销）、设备文档与在线状态、恢复整库备份后找回密钥（现在报 `DESK_CREDENTIALS_MISSING`）。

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
use atm_sync_protocol::desk::keys::roster_key;
use atm_sync_protocol::desk::limits::PROTOCOL_LEVEL;
use atm_sync_protocol::desk::pairing::{self, DeskPairing};
use atm_sync_protocol::desk::roster::{JoinOutcome, JoinRequest, Range, Roster};
use atm_sync_protocol::encoding::{random_bytes, to_hex};
use serde_json::{Value, json};

use crate::config::{DEFAULT_APP_ID, default_device_name, hostname};
use crate::desk::{Changed, DeskConnector, DeskOptions, Round, read_doc};
use crate::errors::Failure;
use crate::outbound;
use crate::relay::{RelayClient, RelayClientOptions};
use crate::secrets::{
    Dpapi, DpapiSecretStore, SecretName, decode_space_secret, encode_space_secret,
};
use crate::snapshot::reader;
use crate::time::{iso, now_ms};
use crate::transport::Transport;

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
}

/// 机器空间的密钥与中继（只在内存里）。
struct Creds {
    relay_url: String,
    token: String,
    space_id: String,
    secret: String,
}

pub struct DeskAdmin {
    o: DeskAdminOptions,
    /// 设置页的操作串行。
    admin: Mutex<()>,
    connector: Mutex<Option<Arc<DeskConnector>>>,
    /// 交给连接器的「项目被同步改过了」通知（[`DeskAdmin::on_change`]）。
    changed: Mutex<Option<Changed>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn local<E: std::fmt::Debug>(e: E) -> Failure {
    Failure::Other(format!("本机库读写失败：{e:?}"))
}

fn fail(code: &str, message: &str) -> Failure {
    Failure::command(code, message)
}

/// 名册里的名字：1～32 个字符、两端无空白。
fn machine_name(name: Option<&str>) -> String {
    let raw = name.map_or_else(|| default_device_name(&hostname()), str::to_owned);
    let clipped: String = raw.trim().chars().take(32).collect();
    clipped.trim().to_owned()
}

impl DeskAdmin {
    pub fn new(o: DeskAdminOptions) -> DeskAdmin {
        DeskAdmin {
            o,
            admin: Mutex::new(()),
            connector: Mutex::new(None),
            changed: Mutex::new(None),
        }
    }

    /// 宿主接线：同步改了哪个项目就告诉谁（手机同步的快照去抖，评审 min-r1 R1-13）。在 [`start`](Self::start)
    /// 之前调用；之后才建出的连接器（开启、加入）同样带上。
    pub fn on_change(&self, changed: Changed) {
        *lock(&self.changed) = Some(changed);
    }

    fn client(&self, relay_url: &str, token: &str) -> Result<RelayClient, Failure> {
        RelayClient::new(RelayClientOptions {
            base_url: relay_url.to_owned(),
            app_id: DEFAULT_APP_ID.to_owned(),
            token: token.to_owned(),
            transport: self.o.transport.clone(),
            timeout: None,
            lifetime: None,
        })
        .map_err(|e| match e {
            crate::relay::ClientError::Url(e) => Failure::Protocol(e),
            crate::relay::ClientError::Relay(e) => Failure::Relay(e),
        })
    }

    fn creds(&self) -> Option<Creds> {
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
        })
    }

    fn save_creds(&self, c: &Creds) -> Result<(), Failure> {
        let s = &self.o.secrets;
        let err = |e: crate::secrets::SecretError| fail(e.reason(), &e.to_string());
        s.write(SecretName::DeskRelayUrl, &c.relay_url)
            .map_err(err)?;
        s.write(SecretName::DeskRelayToken, &c.token).map_err(err)?;
        s.write(
            SecretName::DeskSpaceSecret,
            &encode_space_secret(&c.space_id, &c.secret),
        )
        .map_err(err)
    }

    fn membership(&self) -> Result<Option<(String, u16, String)>, Failure> {
        self.o
            .service
            .store()
            .read(lifecycle::membership)
            .map_err(local)
    }

    /// 开着同步：本机在空间里（ACTIVE）且密钥读得出来。ACTIVE 却读不出密钥（例如恢复了一份开着同步的整库备份，
    /// 密钥文件没跟着回来）报 `DESK_CREDENTIALS_MISSING`，不当作没开（评审 min-r1 R1-7；恢复路径归以后的重新加入）。
    fn active(&self) -> Result<Option<Creds>, Failure> {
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

    fn connector(&self, c: &Creds) -> Result<Arc<DeskConnector>, Failure> {
        let mut slot = lock(&self.connector);
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let made = Arc::new(DeskConnector::new(DeskOptions {
            service: self.o.service.clone(),
            client: self.client(&c.relay_url, &c.token)?,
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

    /// 宿主启动时调用：开着同步就起轮询。返回是否起了。
    pub fn start(&self) -> Result<bool, Failure> {
        let _admin = lock(&self.admin);
        let Some(c) = self.active()? else {
            return Ok(false);
        };
        self.connector(&c)?.start();
        Ok(true)
    }

    /// 宿主退出、或退出同步时：停轮询（等在途的一轮做完）。
    pub fn stop(&self) {
        let taken = lock(&self.connector).take();
        if let Some(c) = taken {
            c.stop();
        }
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
        let client = self.client(relay_url, token)?;
        let (space_id, secret) = atm_sync_protocol::pairing::generate_space()
            .ok_or_else(|| fail("DESK_RANDOM_UNAVAILABLE", "系统随机数不可用"))?;
        let keys = DeskKeys::derive(&secret)?;
        let me = self.new_member(name)?;
        let (roster, site) = Roster::create(me.clone())?;
        let sealed = envelope::seal(
            &keys,
            &roster_key(&space_id)?,
            &roster.to_plaintext()?,
            Kind::Mutable,
        )?;
        if !outbound::desk_roster(&client, &sealed, 0.0)? {
            return Err(fail("DESK_SPACE_TAKEN", "云端已有同一个空间，请重试"));
        }
        let creds = Creds {
            relay_url: client.base_url().to_owned(),
            token: token.to_owned(),
            space_id: space_id.clone(),
            secret,
        };
        self.save_creds(&creds)?;
        let membership = Membership {
            space_id: space_id.clone(),
            device_id: me.dev.clone(),
            site,
            inc: me.inc.to_string(),
        };
        self.o
            .service
            .store()
            .submit_with(Duration::from_secs(120), move |tx| {
                lifecycle::join_space(tx, &membership)?;
                lifecycle::subscribe(tx, "", "kb", None)?;
                lifecycle::publish_existing(tx, "")?;
                Ok::<_, rusqlite::Error>(())
            })
            .map_err(local)?
            .wait()
            .map_err(local)?;
        // 项目的订阅、初始事务与云端清单都由每一轮开头的补齐做（`desk_scope`）：这里失败了，下一轮接着补。
        let connector = self.connector(&creds)?;
        let round = connector.sync_now();
        connector.start_after_round();
        let projects = self.subscribed()?;
        let mut out = self.pairing_value(&creds, &me.name)?;
        out["site"] = json!(site);
        out["projects"] = json!(projects);
        out["round"] = round_value(&round);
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
        let client = self.client(&p.relay_url, &p.relay_token)?;
        let keys = DeskKeys::derive(&p.space_secret)?;
        // 登记之前先把这次加入的身份存下来：名册写成了、应答却丢了时，重试用同一个身份，名册认出是同一台
        // （评审 min-WI11-r1 R1-2）。加入完成后清掉。
        let me = self.pending_member(&p.space_id, name)?;
        let site = self.register(&client, &keys, &p.space_id, me.clone())?;
        let creds = Creds {
            relay_url: client.base_url().to_owned(),
            token: p.relay_token.clone(),
            space_id: p.space_id.clone(),
            secret: p.space_secret.clone(),
        };
        self.save_creds(&creds)?;
        let membership = Membership {
            space_id: p.space_id.clone(),
            device_id: me.dev.clone(),
            site,
            inc: me.inc.to_string(),
        };
        let held = keys.clone();
        let kb_skipped: bool = self
            .o
            .service
            .store()
            .write(move |tx| {
                lifecycle::join_space(tx, &membership)?;
                // 本机原有的项目一律只留在本机（评审 min-r2 重新评估）：同一个事务，之后任何一轮都不会发布它们。
                crate::desk_scope::detach_existing(tx, &held)?;
                // 本机知识库已有条目：不订阅，免得首次拉取盖掉本机没同步过的修改（评审 min-r1 R1-2）。
                let here: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM knowledge_entries)", [], |r| {
                        r.get(0)
                    })?;
                if here {
                    crate::desk_scope::detach(tx, "", "kb")?;
                } else {
                    lifecycle::subscribe(tx, "", "kb", None)?;
                }
                Ok::<_, rusqlite::Error>(here)
            })
            .map_err(local)?;
        // 本机已经记下自己在空间里：未完成的登记身份用不着了（清不掉也不影响，下次加入会被「已加入」挡住）。
        let _ = self.o.secrets.remove(SecretName::DeskPendingJoin);
        let settled =
            crate::desk_scope::reconcile_joined(&self.o.service, &client, &keys, &p.space_id);
        let connector = self.connector(&creds)?;
        let round = connector.sync_now();
        connector.start_after_round();
        let settled = settled?;
        let mut skipped: Vec<Value> = settled
            .skipped
            .iter()
            .map(|(code, why)| json!({ "code": code, "reason": why }))
            .collect();
        if kb_skipped {
            skipped.push(json!({ "code": "", "reason": crate::desk_scope::KB_NOT_EMPTY }));
        }
        Ok(json!({
            "spaceId": p.space_id,
            "site": site,
            "projects": self.subscribed()?,
            "skipped": skipped,
            "round": round_value(&round),
        }))
    }

    /// 退出同步：本机数据保留，只是不再同步。
    pub fn leave(&self, principal: &Principal) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        if self.membership()?.is_none() {
            return Err(fail("DESK_NOT_ENABLED", "这台电脑没有加入多台电脑同步"));
        }
        // 退出提交之后就没有入口再清密钥了：文件读不出来时先停下，什么都不改（评审 sync-tail R2-1）。
        self.secrets_file_ok()?;
        self.stop();
        self.o
            .service
            .store()
            .write(lifecycle::leave)
            .map_err(local)?;
        let s = &self.o.secrets;
        for name in [
            SecretName::DeskRelayUrl,
            SecretName::DeskRelayToken,
            SecretName::DeskSpaceSecret,
            SecretName::DeskPendingJoin,
        ] {
            s.remove(name)
                .map_err(|e| fail(e.reason(), &e.to_string()))?;
        }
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

    /// 状态：是否开着、空间与机器号、各项目、待上传与暂存的条数、出站是否暂停、最近一轮。不含任何秘密。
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
        let (projects, pending, staged): (Vec<Value>, i64, i64) = self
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
                    .collect::<rusqlite::Result<_>>()?;
                let count = |sql: &str| tx.query_row(sql, [], |r| r.get::<_, i64>(0));
                Ok::<_, rusqlite::Error>((
                    projects,
                    count("SELECT count(*) FROM sync_outbox WHERE state = 'PENDING'")?,
                    count("SELECT count(*) FROM sync_inbox WHERE state = 'STAGED'")?,
                ))
            })
            .map_err(local)?;
        let (last, last_at, usage, secrets_problem) = lock(&self.connector)
            .as_ref()
            .map_or((None, None, None, None), |c| {
                (c.last(), c.last_at(), c.usage(), c.secrets_problem())
            });
        Ok(json!({
            "enabled": enabled,
            "problem": problem,
            "name": machine_name(self.o.device_name.as_deref()),
            "relayReady": self.saved_relay(principal)?.is_some(),
            "spaceId": membership.as_ref().map(|m| &m.0),
            "site": membership.as_ref().map(|m| m.1),
            "state": membership.as_ref().map(|m| &m.2),
            "projects": projects,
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
        }))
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

    fn refuse_if_member(&self) -> Result<(), Failure> {
        match self.membership()? {
            None => Ok(()),
            Some((_, _, state)) if state == "ACTIVE" => Err(fail(
                "DESK_ALREADY_JOINED",
                "这台电脑已经在多台电脑同步里了",
            )),
            Some(_) => Err(fail(
                "DESK_REJOIN_UNSUPPORTED",
                "这台电脑退出过同步：重新加入尚未实现",
            )),
        }
    }

    /// 开启、加入在动中继之前的预检：DPAPI 可用，且密钥文件能通过严格读取（评审 sync-tail R2-1）。
    fn secrets_writable(&self) -> Result<(), Failure> {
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
    fn pending_member(&self, space_id: &str, name: Option<&str>) -> Result<JoinRequest, Failure> {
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
        let dev = format!("pc-{}", to_hex(&random_bytes::<6>().ok_or_else(random)?));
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

    /// 名册里 CAS 登记本机，返回分到的机器号。
    fn register(
        &self,
        client: &RelayClient,
        keys: &DeskKeys,
        space_id: &str,
        req: JoinRequest,
    ) -> Result<u16, Failure> {
        let key = roster_key(space_id)?;
        for _ in 0..5 {
            let (plain, revision) = read_doc(client, keys, space_id, &key)?.ok_or_else(|| {
                fail(
                    "DESK_SPACE_NOT_FOUND",
                    "云端没有这个同步空间：配对码可能已失效",
                )
            })?;
            let value: Value = serde_json::from_slice(&plain)
                .map_err(|_| fail("DESK_ROSTER_INVALID", "云端的机器名册读不懂"))?;
            let roster = Roster::parse(&value)?;
            let (next, site) = match atm_sync_protocol::desk::roster::join(&roster, req.clone())? {
                JoinOutcome::Joined { roster, site } => (roster, site),
                JoinOutcome::AlreadyMember { site } => return Ok(site),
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
            };
            let sealed = envelope::seal(keys, &key, &next.to_plaintext()?, Kind::Mutable)?;
            if outbound::desk_roster(client, &sealed, revision)? {
                return Ok(site);
            }
        }
        Err(fail("DESK_ROSTER_BUSY", "云端的机器名册一直在变：稍后再试"))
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
