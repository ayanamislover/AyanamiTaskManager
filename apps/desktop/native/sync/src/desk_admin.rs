//! 机器空间的开启、加入、退出与宿主接线（ADR-019 WI-09、WI-10 的最小实现，用户决定 ATM-D-796）。
//!
//! 场景只有一个：同一个人在第二台电脑上接着干活。
//!
//! ```text
//! enable(中继地址, token, 名字)   本机生成空间与密钥 → 建名册（本机 S0）→ 密钥用 DPAPI 存本机 → 一个写事务里加入空间、
//!                                订阅全部 ACTIVE 项目与知识库、把现有条目作为初始事务写进发件表 → 写代码占位与项目
//!                                清单 → 上传 → 起轮询 → 返回配对码（atmd1:）
//! join(配对码, 名字)             解码 → 名册里 CAS 登记本机 → 存密钥 → 读项目清单，本机没有的项目按同 ID、同代码建出
//!                                → 订阅 → 立即同步一轮（拉到首次完整数据）→ 起轮询
//! leave()                       停轮询 → 删范围、项目 LEFT、空间 PAUSED → 删本机的机器空间密钥。本机数据原样保留
//! sync_now() / status()         立即同步一轮 / 状态（不含任何秘密）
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
//! 条目不标撤销）、开启之后新建的项目自动发布、设备文档与在线状态。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use atm_domain::capability::{self, Capability};
use atm_domain::principal::Principal;
use atm_service::write::Service;
use atm_store::sync::lifecycle::{self, Membership};
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::docs::{CodeDoc, ProjectManifest};
use atm_sync_protocol::desk::envelope::{self, Kind};
use atm_sync_protocol::desk::ids::Inc;
use atm_sync_protocol::desk::keys::{
    DeskKeyKind, Scope, classify, code_key, project_manifest_key, roster_key, space_prefix,
};
use atm_sync_protocol::desk::limits::PROTOCOL_LEVEL;
use atm_sync_protocol::desk::pairing::{self, DeskPairing};
use atm_sync_protocol::desk::roster::{JoinOutcome, JoinRequest, Range, Roster};
use atm_sync_protocol::encoding::{random_bytes, to_hex};
use serde_json::{Value, json};

use crate::config::{DEFAULT_APP_ID, default_device_name, hostname};
use crate::desk::{DeskConnector, DeskOptions, Round, read_doc};
use crate::errors::Failure;
use crate::outbound::{self, DeskPut};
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
        }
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

    /// 开着同步：本机在空间里（ACTIVE）且密钥读得出来。
    fn active(&self) -> Result<Option<Creds>, Failure> {
        Ok(match self.membership()? {
            Some((_, _, state)) if state == "ACTIVE" => self.creds(),
            _ => None,
        })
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
        let hashes: Vec<(String, String, String)> = self
            .active_projects()?
            .into_iter()
            .map(|(id, code)| {
                let p = keys.project_hash(&id);
                (id, code, p)
            })
            .collect();
        let rows = hashes.clone();
        self.o
            .service
            .store()
            .submit_with(Duration::from_secs(120), move |tx| {
                lifecycle::join_space(tx, &membership)?;
                for (id, _, p) in &rows {
                    lifecycle::subscribe(tx, id, p, Some(site))?;
                }
                lifecycle::subscribe(tx, "", "kb", None)?;
                for (id, _, _) in &rows {
                    lifecycle::publish_existing(tx, id)?;
                }
                lifecycle::publish_existing(tx, "")?;
                Ok::<_, rusqlite::Error>(())
            })
            .map_err(local)?
            .wait()
            .map_err(local)?;
        for (id, code, p) in &hashes {
            self.publish_manifest(&client, &keys, &space_id, id, code, p, site)?;
        }
        let round = self.connector(&creds)?.sync_now();
        self.connector(&creds)?.start();
        let mut out = self.pairing_value(&creds, &me.name)?;
        out["site"] = json!(site);
        out["projects"] = json!(hashes.iter().map(|h| &h.1).collect::<Vec<_>>());
        out["round"] = round_value(&round);
        Ok(out)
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
        let me = self.new_member(name)?;
        let site = self.register(&client, &keys, &p.space_id, me.clone())?;
        let manifests = self.manifests(&client, &keys, &p.space_id)?;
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
        let subscribed: (Vec<String>, Vec<String>) = self
            .o
            .service
            .store()
            .write(move |tx| {
                lifecycle::join_space(tx, &membership)?;
                let (mut taken, mut skipped) = (Vec::new(), Vec::new());
                for (m, hash) in &manifests {
                    let by_id: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1)",
                        [&m.id],
                        |r| r.get(0),
                    )?;
                    if !by_id {
                        let by_code: bool = tx.query_row(
                            "SELECT EXISTS (SELECT 1 FROM projects WHERE code = ?1)",
                            [&m.code],
                            |r| r.get(0),
                        )?;
                        if by_code {
                            // 同代码不同 ID 的合并改号推迟（ATM-D-796）。
                            skipped.push(m.code.clone());
                            continue;
                        }
                        lifecycle::create_project(tx, &m.id, &m.code)?;
                    }
                    lifecycle::subscribe(tx, &m.id, hash, Some(m.home))?;
                    taken.push(m.code.clone());
                }
                lifecycle::subscribe(tx, "", "kb", None)?;
                Ok::<_, rusqlite::Error>((taken, skipped))
            })
            .map_err(local)?;
        let connector = self.connector(&creds)?;
        let round = connector.sync_now();
        connector.start();
        Ok(json!({
            "spaceId": p.space_id,
            "site": site,
            "projects": subscribed.0,
            "skipped": subscribed.1,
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
        ] {
            s.remove(name)
                .map_err(|e| fail(e.reason(), &e.to_string()))?;
        }
        Ok(json!({ "left": true }))
    }

    /// 立即同步一轮（设置页「立即同步」）。
    pub fn sync_now(&self, principal: &Principal) -> Result<Round, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let c = self
            .active()?
            .ok_or_else(|| fail("DESK_NOT_ENABLED", "这台电脑还没有开启多台电脑同步"))?;
        self.connector(&c)?.sync_now()
    }

    /// 状态：是否开着、空间与机器号、各项目、待上传与暂存的条数、出站是否暂停、最近一轮。不含任何秘密。
    pub fn status(&self, principal: &Principal) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncStatus)?;
        let membership = self.membership()?;
        let enabled = self.active()?.is_some();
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
        let last = lock(&self.connector).as_ref().and_then(|c| c.last());
        Ok(json!({
            "enabled": enabled,
            "spaceId": membership.as_ref().map(|m| &m.0),
            "site": membership.as_ref().map(|m| m.1),
            "state": membership.as_ref().map(|m| &m.2),
            "projects": projects,
            "pendingUpload": pending,
            "staged": staged,
            "paused": self.o.service.sync_paused(&reader())?,
            "polling": lock(&self.connector).is_some(),
            "last": last.map(|r| round_value(&r)),
        }))
    }

    // ---------- 内部 ----------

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

    fn secrets_writable(&self) -> Result<(), Failure> {
        match self.o.secrets.unavailable_reason() {
            Some(reason) => Err(fail("SECRET_STORE_UNAVAILABLE", reason)),
            None => Ok(()),
        }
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

    fn active_projects(&self) -> Result<Vec<(String, String)>, Failure> {
        self.o
            .service
            .store()
            .read(|tx| {
                tx.prepare(
                    "SELECT id, code FROM projects WHERE lifecycle = 'ACTIVE' ORDER BY code",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()
            })
            .map_err(local)
    }

    /// 写代码占位与项目清单（CAS 0，经出站出口）。
    #[allow(clippy::too_many_arguments)]
    fn publish_manifest(
        &self,
        client: &RelayClient,
        keys: &DeskKeys,
        space_id: &str,
        id: &str,
        code: &str,
        p_hash: &str,
        site: u16,
    ) -> Result<(), Failure> {
        let code_doc = CodeDoc {
            project: id.to_owned(),
            code: code.to_owned(),
        };
        let manifest = ProjectManifest {
            id: id.to_owned(),
            code: code.to_owned(),
            home: site,
            deleted: false,
            extra: Default::default(),
        };
        let docs = [
            (
                code_key(space_id, &keys.code_hash(code))?,
                serde_json::to_vec(&code_doc.to_json()).unwrap_or_default(),
            ),
            (
                project_manifest_key(space_id, &Scope::project(p_hash)?)?,
                manifest.to_plaintext()?,
            ),
        ];
        for (key, plain) in docs {
            let sealed = envelope::seal(keys, &key, &plain, Kind::Mutable)?;
            match outbound::desk_object(&self.o.service, client, &sealed)? {
                DeskPut::Written | DeskPut::Exists => {}
                DeskPut::Paused => return Ok(()),
            }
        }
        Ok(())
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

    /// 云端的项目清单（未删除的），连同它的 `P`。
    fn manifests(
        &self,
        client: &RelayClient,
        keys: &DeskKeys,
        space_id: &str,
    ) -> Result<Vec<(ProjectManifest, String)>, Failure> {
        let mut out = Vec::new();
        for meta in client.list_documents(&format!("{}p/", space_prefix(space_id)?))? {
            let Some(c) = classify(space_id, &meta.key) else {
                continue;
            };
            let DeskKeyKind::ProjectManifest(Scope::Project(p)) = c.kind else {
                continue;
            };
            if c.shard.is_some() {
                continue;
            }
            let Some((plain, _)) = read_doc(client, keys, space_id, &c.logical_key)? else {
                continue;
            };
            let value: Value = serde_json::from_slice(&plain)
                .map_err(|_| fail("DESK_MANIFEST_INVALID", "云端的项目清单读不懂"))?;
            let m = ProjectManifest::parse(&value)?;
            if !m.deleted && keys.project_hash(&m.id) == p {
                out.push((m, p));
            }
        }
        Ok(out)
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

fn round_value(r: &Result<Round, Failure>) -> Value {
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
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}
