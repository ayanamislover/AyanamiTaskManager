//! 局域网直连（ADR-021 §1、§2）：主机一侧起中继、等另一台连过来；另一台按地址和码连过去。
//!
//! ```text
//! host(名字)              生成 20 位码 → 起中继（`atm_lan_relay`，自己的端口）→ 返回 {code, addresses, port}。再调一次
//!                         返回同一份。另一台建好名册之后，本机自动加入、拉下项目（重启之后接着等）
//! connect(地址, 码, 名字)  连上主机 → 建名册、发布现有项目（名册已经在了就按下一台加入）→ 立即同步一轮
//! set_address(地址)       主机的地址变了：连得上、码对得上才换
//! leave()                 与中继方式同一个入口：停中继、删中继的数据与码。本机数据都留着，之后可以再开启
//! ```
//!
//! 空间、密钥、令牌都由码派生，所以本机只记一项 [`LanLink`]（与别的同步密钥同一个加密文件）：一次写入，没有「写了一半」。
//! 连不上、码不对、版本不同都在写任何东西之前就停下，改对了再试即可。
//!
//! 主机自己的连接器在进程内直接调中继（[`InProcess`]），不走网络；端口被占用时本机照常同步，端口空出来就接着开。

use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, TryLockError};
use std::thread::JoinHandle;
use std::time::Duration;

use atm_domain::capability::{self, Capability};
use atm_domain::principal::Principal;
use atm_lan_relay::{Head, Relay, Server};
use atm_store::sync::lifecycle;
use atm_sync_protocol::desk::DeskKeys;
use atm_sync_protocol::desk::keys::{roster_key, space_prefix};
use atm_sync_protocol::desk::lan::{LAN_PORT, LanCode, is_lan_ip, normalize_desk_url};
use serde_json::{Value, json};

use crate::desk::{RELAY_LOST, explain_lan, read_doc};
use crate::desk_admin::{Creds, Desk, fail, local, lock, round_value};
use crate::errors::Failure;
use crate::relay::RelayClient;
use crate::secrets::SecretName;
use crate::transport::{Cancel, HttpRequest, HttpResponse, NetFailure, Transport, run_cancellable};

/// 主机在 `<数据目录>/sync` 下的中继库。
pub const RELAY_FILE: &str = "lan-relay.sqlite";
/// 一个请求的上限：同一个网络里，十秒还没答就是不在。
pub(crate) const LAN_TIMEOUT: Duration = Duration::from_secs(10);
/// 主机多久看一次「另一台连过来了没有、端口空出来了没有」（都只看本机）。
const TEND: Duration = Duration::from_secs(1);

/// 局域网直连的本机记录：码，以及主机的地址（本机就是主机时没有）。`Debug` 不打印码。
#[derive(Debug, Clone)]
pub(crate) struct LanLink {
    pub code: LanCode,
    pub address: Option<String>,
    /// 用户给主机起的名字；加入名册时用。
    pub name: Option<String>,
}

impl LanLink {
    pub fn is_host(&self) -> bool {
        self.address.is_none()
    }

    fn parse(saved: &str) -> Option<LanLink> {
        let v: Value = serde_json::from_str(saved).ok()?;
        let text = |name: &str| v[name].as_str().map(str::to_owned);
        Some(LanLink {
            code: LanCode::parse(v["code"].as_str()?)?,
            address: text("address"),
            name: text("name"),
        })
    }

    fn to_json(&self) -> String {
        json!({ "code": self.code.display(), "address": self.address, "name": self.name })
            .to_string()
    }
}

/// 开着的主机。
pub(crate) struct Hosting {
    relay: Arc<Relay>,
    server: Option<Server>,
    /// 等另一台、等端口的后台线程；两样都等到了它就结束。
    tending: Option<(Cancel, JoinHandle<()>)>,
    /// 端口没开成、或自动加入没成的原因（状态里给人看）。
    problem: Option<Failure>,
}

impl Hosting {
    fn listen(&mut self, on: Option<IpAddr>, port: u16) {
        let opened = atm_lan_relay::bind(on, port)
            .and_then(|listener| Server::start(self.relay.clone(), listener));
        match opened {
            Ok(server) => {
                self.server = Some(server);
                self.problem = None;
            }
            Err(_) => {
                self.problem = Some(fail(
                    "DESK_PORT_BUSY",
                    &format!(
                        "端口 {port} 被别的程序占用，另一台电脑暂时连不进来：关掉那个程序后会自动恢复"
                    ),
                ));
            }
        }
    }
}

/// 主机自己的连接器用的 [`Transport`]：直接调中继的处理函数。
struct InProcess(Arc<Relay>);

impl Transport for InProcess {
    fn send(&self, request: &HttpRequest, _: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        let failed = NetFailure::Failed { code: None };
        let url = url::Url::parse(&request.url).map_err(|_| failed)?;
        let headers: Vec<(&str, &str)> = request
            .headers
            .iter()
            .map(|(n, v)| (*n, v.as_str()))
            .collect();
        let head = Head {
            method: request.method,
            path: url.path(),
            query: url.query().unwrap_or_default(),
            headers: &headers,
            from: None,
        };
        let r = self
            .0
            .handle(&head, request.body.as_deref().unwrap_or_default());
        Ok(HttpResponse {
            status: r.status,
            headers: Vec::new(),
            body: r.body,
        })
    }
}

/// 名字先在这里解析成局域网里的地址再发：令牌走的是明文 http，名字被解析到外面去时不能发出去；`<电脑名>.local`
/// 同时有公网 IPv6 时也不会挑中它（主机只收局域网来源）。解析结果留到下一次连不上为止。
struct ToLan {
    inner: Arc<dyn Transport>,
    found: Mutex<Option<IpAddr>>,
}

impl ToLan {
    fn resolve(name: &str) -> Option<IpAddr> {
        let found = (name, LAN_PORT).to_socket_addrs().ok()?;
        Self::pick(found.map(|a| a.ip()))
    }

    /// 只要局域网里的，IPv4 优先。
    fn pick(found: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
        let mut near: Vec<IpAddr> = found
            .map(|ip| ip.to_canonical())
            // 链路本地的 IPv6 要带网卡号，写不进 URL。
            .filter(|ip| {
                is_lan_ip(*ip) && !matches!(ip, IpAddr::V6(a) if a.is_unicast_link_local())
            })
            .collect();
        near.sort_by_key(IpAddr::is_ipv6);
        near.first().copied()
    }
}

impl Transport for ToLan {
    fn send(&self, request: &HttpRequest, cancel: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
        let Ok(mut url) = url::Url::parse(&request.url) else {
            return Err(NetFailure::Failed { code: None });
        };
        let name = match url.host() {
            Some(url::Host::Domain(name)) if url.scheme() == "http" => name.to_owned(),
            _ => return self.inner.send(request, cancel),
        };
        let known = *lock(&self.found);
        let ip = match known {
            Some(ip) => ip,
            None => run_cancellable(cancel, Some(request.timeout), move || {
                Self::resolve(&name).ok_or_else(|| NetFailure::Failed {
                    code: Some("NAME_NOT_RESOLVED".to_owned()),
                })
            })?,
        };
        *lock(&self.found) = Some(ip);
        let _ = url.set_ip_host(ip);
        let request = HttpRequest {
            url: url.into(),
            ..request.clone()
        };
        let reply = self.inner.send(&request, cancel);
        if reply.is_err() {
            *lock(&self.found) = None;
        }
        reply
    }
}

/// 连接主机的传输层（见 [`ToLan`]）。
pub(crate) fn to_lan(inner: Arc<dyn Transport>) -> Arc<dyn Transport> {
    Arc::new(ToLan {
        inner,
        found: Mutex::new(None),
    })
}

/// 本机的数据库结构版本：两台不同就不同步，免得旧版把新字段写空。
pub(crate) fn schema() -> i64 {
    atm_store::MIGRATIONS.last().map_or(0, |m| m.version)
}

impl Desk {
    // ---------- 入口（USER_ONLY） ----------

    /// 让另一台电脑连到这台：起中继，返回要抄到另一台的地址与码。已经开着时返回同一份。
    pub fn host(
        self: &Arc<Self>,
        principal: &Principal,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        capability::require(principal, Capability::SyncPairingCreate)?;
        let _admin = lock(&self.admin);
        if let Some(link) = self.lan_link().filter(LanLink::is_host) {
            if lock(&self.hosting).is_none() {
                self.open_host(&link)?;
            }
            return Ok(self.hosting_value(&link));
        }
        self.refuse_if_member()?;
        self.secrets_writable()?;
        let link = LanLink {
            code: LanCode::generate()
                .ok_or_else(|| fail("DESK_RANDOM_UNAVAILABLE", "系统随机数不可用"))?,
            address: None,
            name: name.map(str::to_owned),
        };
        // 先占住端口、起好中继，再存码：哪一步不成都等于没开过。
        let done = self.open_host(&link).and_then(|()| {
            self.o
                .secrets
                .write(SecretName::DeskLan, &link.to_json())
                .map_err(|e| fail(e.reason(), &e.to_string()))
        });
        if let Err(e) = done {
            self.close_host();
            self.remove_relay();
            return Err(e);
        }
        Ok(self.hosting_value(&link))
    }

    /// 连到主机。本机现有的项目发布上去；主机上已经有别的电脑先连过时，按下一台加入。
    pub fn connect(
        &self,
        principal: &Principal,
        address: &str,
        code: &str,
        name: Option<&str>,
    ) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let link = LanLink {
            code: LanCode::parse(code)
                .ok_or_else(|| fail("DESK_CODE_INVALID", "码不对：照主机上显示的 20 位再输一遍"))?,
            address: Some(address_of(address)?),
            name: None,
        };
        self.refuse_if_member()?;
        self.secrets_writable()?;
        let creds = Creds::of_lan(&link);
        let client = self.client_of(&creds, None)?;
        // 地址、码、版本都在这一个请求里见分晓，之前什么都没写。
        client
            .refresh(&space_prefix(&creds.space_id)?)
            .map_err(|e| explain_lan(e.into(), false))?;
        let keys = DeskKeys::derive(&creds.secret)?;
        let me = self.pending_member(&creds.space_id, name)?;
        let (past, used) = self.past()?;
        let (host, host_used) = client.host();
        let used = used.max(host_used);
        // 建名册的一台沿用自己原来的机器号；没有、或主机也用过同一个号时，取谁都没用过的（全新的两台就是 0）。
        let first = match past {
            Some(p) if Some(p) != host => p,
            _ => u16::try_from(used).unwrap_or(0),
        };
        let (site, publisher) = self
            .register(
                &client,
                &keys,
                &creds.space_id,
                me.clone(),
                name.is_none(),
                Some((first, used)),
            )
            .map_err(|e| explain_lan(e, false))?;
        self.save_link(&link)?;
        let mut out = self.enter(&creds, &keys, &me, site, publisher)?;
        out["address"] = json!(shown(&link));
        Ok(out)
    }

    /// 主机的地址变了（换了路由器、主机换了端口）：连得上、码对得上才换。
    pub fn set_address(&self, principal: &Principal, address: &str) -> Result<Value, Failure> {
        capability::require(principal, Capability::SyncConfigure)?;
        let _admin = lock(&self.admin);
        let Some(mut link) = self.lan_link().filter(|l| !l.is_host()) else {
            return Err(fail(
                "DESK_NOT_CONNECTED",
                "这台电脑没有连着局域网里的主机，没有地址可改",
            ));
        };
        if self.active()?.is_none() {
            return Err(fail("DESK_NOT_ENABLED", "这台电脑还没有开启多台电脑同步"));
        }
        link.address = Some(address_of(address)?);
        let creds = Creds::of_lan(&link);
        let client = self.client_of(&creds, None)?;
        let keys = DeskKeys::derive(&creds.secret)?;
        read_doc(
            &client,
            &keys,
            &creds.space_id,
            &roster_key(&creds.space_id)?,
        )
        .map_err(|e| explain_lan(e, true))?
        .ok_or_else(|| fail("DESK_RELAY_LOST", RELAY_LOST))?;
        self.save_link(&link)?;
        let old = lock(&self.connector).take();
        if let Some(old) = old {
            old.stop();
        }
        let connector = self.connector(&creds)?;
        let round = connector.sync_now();
        connector.start_after_round();
        Ok(json!({ "address": shown(&link), "round": round_value(&round) }))
    }

    // ---------- 主机 ----------

    pub(crate) fn lan_link(&self) -> Option<LanLink> {
        LanLink::parse(&self.o.secrets.read(SecretName::DeskLan)?)
    }

    fn save_link(&self, link: &LanLink) -> Result<(), Failure> {
        self.o
            .secrets
            .write(SecretName::DeskLan, &link.to_json())
            .map_err(|e| fail(e.reason(), &e.to_string()))
    }

    fn relay_path(&self) -> PathBuf {
        self.o
            .secrets
            .path()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(RELAY_FILE)
    }

    /// 起中继。以前用过的端口被占着时照样返回（本机的同步不受影响），后台接着试。
    pub(crate) fn open_host(self: &Arc<Self>, link: &LanLink) -> Result<(), Failure> {
        let space = link.code.derive();
        let path = self.relay_path();
        let broken = |e: String| {
            Failure::command(
                "DESK_RELAY_UNAVAILABLE",
                format!("主机的同步数据打不开：{e}"),
            )
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| broken(e.to_string()))?;
        }
        let relay =
            Arc::new(Relay::open(&path, &space.space_id, &space.token, schema()).map_err(broken)?);
        let mut hosting = Hosting {
            relay: relay.clone(),
            server: None,
            tending: None,
            problem: None,
        };
        match relay.port() {
            Some(port) => hosting.listen(self.o.listen, port),
            None => {
                let busy = |e: std::io::Error| {
                    Failure::command(
                        "DESK_PORT_BUSY",
                        format!("开不了供另一台电脑连接的端口（从 {LAN_PORT} 起）：{e}"),
                    )
                };
                let listener = atm_lan_relay::bind_free(self.o.listen).map_err(busy)?;
                let port = listener.local_addr().map_err(busy)?.port();
                hosting.server = Some(Server::start(relay.clone(), listener).map_err(busy)?);
                relay.set_port(port).map_err(broken)?;
            }
        }
        let (past, used) = self.past()?;
        relay.introduce(past, used);
        if hosting.server.is_none() || self.active_site()?.is_none() {
            let cancel = Cancel::new();
            let (desk, stop) = (self.clone(), cancel.clone());
            let handle = std::thread::spawn(move || {
                while stop.sleep(TEND) {
                    if desk.tend() {
                        return;
                    }
                }
            });
            hosting.tending = Some((cancel, handle));
        }
        *lock(&self.hosting) = Some(hosting);
        Ok(())
    }

    /// 主机还差什么就补什么：端口没开成的再开一次；另一台建好名册了就加入。都齐了返回 `true`。
    fn tend(&self) -> bool {
        let (listening, relay) = {
            let mut slot = lock(&self.hosting);
            let Some(h) = slot.as_mut() else {
                return true;
            };
            if h.server.is_none() {
                h.listen(self.o.listen, h.relay.port().unwrap_or(LAN_PORT));
            }
            (h.server.is_some(), h.relay.clone())
        };
        match self.active_site() {
            // 已经加入了：之前没加入成的原因过时了（端口的问题在，说明还没开成）。
            Ok(Some(_)) if listening => {
                if let Some(h) = lock(&self.hosting).as_mut() {
                    h.problem = None;
                }
                return true;
            }
            Ok(None) if relay.has_roster() => {}
            _ => return false,
        }
        // 设置页的操作正占着：下次再来。这里不能等——它可能正是在等这个线程停下的「停止」。
        let _admin = match self.admin.try_lock() {
            Ok(held) => held,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        if let Err(e) = self.join_own(&relay)
            && let Some(h) = lock(&self.hosting).as_mut()
        {
            h.problem = Some(crate::desk::explain(e));
        }
        // 加没加入成，下一次看本机的记录。
        false
    }

    /// 名册已经由另一台建好：本机按下一台加入自己托管的空间。
    fn join_own(&self, relay: &Relay) -> Result<(), Failure> {
        let Some(link) = self.lan_link().filter(LanLink::is_host) else {
            return Err(local("主机的码不见了"));
        };
        let creds = Creds::of_lan(&link);
        let client = self.client_of(&creds, None)?;
        client.refresh(&space_prefix(&creds.space_id)?)?;
        let keys = DeskKeys::derive(&creds.secret)?;
        let name = link.name.as_deref();
        let me = self.pending_member(&creds.space_id, name)?;
        let (site, _) = self.register(
            &client,
            &keys,
            &creds.space_id,
            me.clone(),
            name.is_none(),
            None,
        )?;
        let entered = self.enter(&creds, &keys, &me, site, false);
        let (site, used) = self.past()?;
        relay.introduce(site, used);
        entered.map(|_| ())
    }

    /// 主机自己的连接器用的客户端。中继没开起来是 `None`。
    pub(crate) fn own_transport(&self) -> Option<Arc<dyn Transport>> {
        let relay = lock(&self.hosting).as_ref()?.relay.clone();
        Some(Arc::new(InProcess(relay)))
    }

    /// 停下后台的等待。要在停连接器之前：它可能正要建一个。
    pub(crate) fn stop_tending(&self) {
        let tending = lock(&self.hosting).as_mut().and_then(|h| h.tending.take());
        if let Some((cancel, handle)) = tending {
            cancel.cancel();
            let _ = handle.join();
        }
    }

    /// 关掉中继（连接器已经停了）。
    pub(crate) fn close_host(&self) {
        self.stop_tending();
        let taken = lock(&self.hosting).take();
        drop(taken);
    }

    /// 删掉主机的中继数据（只有密文）。删不掉也不要紧：下次托管时先清空。
    pub(crate) fn remove_relay(&self) {
        let path = self.relay_path();
        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.clone().into_os_string();
            file.push(suffix);
            let _ = std::fs::remove_file(file);
        }
    }

    // ---------- 给界面 ----------

    fn hosting_value(&self, link: &LanLink) -> Value {
        let port = self.host_port();
        json!({
            "code": link.code.display(),
            "addresses": addresses(port),
            "port": port,
        })
    }

    fn host_port(&self) -> u16 {
        lock(&self.hosting)
            .as_ref()
            .and_then(|h| h.relay.port())
            .unwrap_or(LAN_PORT)
    }

    /// 状态里关于局域网的几项：`link`、`hosting`、`addresses`、`port`、`address`，以及主机自己的问题。
    pub(crate) fn lan_status(&self, enabled: bool) -> (Value, Option<Value>) {
        let link = self.lan_link();
        let hosting = link.as_ref().is_some_and(LanLink::is_host);
        let kind = match &link {
            Some(_) if enabled || hosting => Some("lan"),
            None if enabled => Some("relay"),
            _ => None,
        };
        let port = hosting.then(|| self.host_port());
        let closed = fail(
            "DESK_RELAY_UNAVAILABLE",
            "主机的同步数据没有打开：重启这台电脑上的 ATM",
        );
        let problem = match lock(&self.hosting).as_ref() {
            Some(h) => h.problem.clone(),
            None => hosting.then_some(closed),
        }
        .map(|e| {
            let (_, code, message) = crate::desk_admin::public_error(&e);
            json!({ "code": code, "message": message })
        });
        (
            json!({
                "link": kind,
                "hosting": hosting,
                "addresses": port.map(addresses).unwrap_or_default(),
                "port": port,
                "address": link.as_ref().filter(|_| enabled).and_then(shown),
            }),
            problem,
        )
    }

    /// `site` 号机最近一次出现的时间：主机看它上次来请求，连接的一方看上一次同步成功（那时主机一定在）。
    pub(crate) fn last_seen(&self, site: u16) -> Option<String> {
        if let Some(h) = lock(&self.hosting).as_ref() {
            return h.relay.last_seen(site).map(crate::time::iso);
        }
        let connector = lock(&self.connector).clone()?;
        (connector.client().host().0 == Some(site))
            .then(|| connector.last_ok_at())
            .flatten()
    }
}

fn address_of(input: &str) -> Result<String, Failure> {
    normalize_desk_url(input).map_err(|_| {
        fail(
            "DESK_ADDRESS_INVALID",
            "地址不对：填主机上显示的地址，例如 192.168.1.20 或 mac-mini.local",
        )
    })
}

/// 要在另一台上输入的地址：默认端口不用写。
fn addresses(port: u16) -> Vec<String> {
    let suffix = if port == LAN_PORT {
        String::new()
    } else {
        format!(":{port}")
    };
    atm_lan_relay::net::local_name()
        .into_iter()
        .chain(
            atm_lan_relay::net::addresses()
                .iter()
                .map(ToString::to_string),
        )
        .map(|a| a + &suffix)
        .collect()
}

/// 主机的地址，照人输入的样子（不带 `http://` 与默认端口）。
fn shown(link: &LanLink) -> Option<String> {
    let address = link.address.as_deref()?;
    let bare = address.strip_prefix("http://").unwrap_or(address);
    let default = format!(":{LAN_PORT}");
    Some(bare.strip_suffix(&default).unwrap_or(bare).to_owned())
}

impl Creds {
    pub(crate) fn of_lan(link: &LanLink) -> Creds {
        let s = link.code.derive();
        Creds {
            relay_url: link
                .address
                .clone()
                .unwrap_or_else(|| format!("http://localhost:{LAN_PORT}")),
            token: s.token,
            space_id: s.space_id,
            secret: s.secret,
            lan: Some(link.is_host()),
        }
    }
}

impl Desk {
    /// 本机在空间里的机器号；没加入或已退出是 `None`。
    pub(crate) fn active_site(&self) -> Result<Option<u16>, Failure> {
        Ok(self.membership()?.filter(|m| m.2 == "ACTIVE").map(|m| m.1))
    }

    /// 本机以前（或现在）的机器号，以及本机数据里用到过的机器号都小于几。
    pub(crate) fn past(&self) -> Result<(Option<u16>, u32), Failure> {
        self.o
            .service
            .store()
            .read(|tx| {
                Ok::<_, rusqlite::Error>((
                    lifecycle::membership(tx)?.map(|m| m.1),
                    lifecycle::sites_used(tx)?,
                ))
            })
            .map_err(local)
    }

    pub(crate) fn lan_client(&self, c: &Creds, site: Option<u16>) -> Result<RelayClient, Failure> {
        let transport = if c.lan == Some(true) {
            self.own_transport().ok_or_else(|| {
                fail(
                    "DESK_RELAY_UNAVAILABLE",
                    "主机的同步数据没有打开：重启这台电脑上的 ATM",
                )
            })?
        } else {
            to_lan(self.o.transport.clone())
        };
        crate::desk_admin::client(
            |o| RelayClient::lan(o, schema(), site),
            c,
            transport,
            Some(LAN_TIMEOUT),
            Some(Cancel::new()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名字解析到公网地址时一个字节都不发（令牌走明文）；解析到局域网才发，发给解析出来的那个地址。
    #[test]
    fn plain_http_only_ever_goes_to_an_address_of_ones_own_network() {
        struct Record(Mutex<Vec<String>>);
        impl Transport for Record {
            fn send(&self, r: &HttpRequest, _: &[&Cancel]) -> Result<HttpResponse, NetFailure> {
                lock(&self.0).push(r.url.clone());
                Err(NetFailure::Timeout)
            }
        }
        let sent = Arc::new(Record(Mutex::default()));
        let t = to_lan(sent.clone());
        let get = |url: &str| {
            t.send(
                &HttpRequest {
                    method: "GET",
                    url: url.into(),
                    headers: Vec::new(),
                    body: None,
                    timeout: LAN_TIMEOUT,
                },
                &[],
            )
            .unwrap_err()
        };
        assert_eq!(
            get("http://no-such-computer.invalid:8790/x"),
            NetFailure::Failed {
                code: Some("NAME_NOT_RESOLVED".into())
            }
        );
        assert!(lock(&sent.0).is_empty());
        let pick = |ips: &[&str]| ToLan::pick(ips.iter().map(|ip| ip.parse().unwrap()));
        assert_eq!(pick(&["8.8.8.8", "2001:db8::1", "fe80::1"]), None);
        assert_eq!(
            pick(&["2001:db8::1", "fd00::2", "8.8.8.8", "192.168.1.5"]),
            "192.168.1.5".parse().ok()
        );
        assert_eq!(pick(&["2001:db8::1", "fd00::2"]), "fd00::2".parse().ok());
        get("http://localhost:8790/x?y=1");
        get("http://192.168.1.20:8790/x");
        get("https://relay.example.com/x");
        assert_eq!(
            *lock(&sent.0),
            [
                "http://127.0.0.1:8790/x?y=1",
                "http://192.168.1.20:8790/x",
                "https://relay.example.com/x"
            ]
        );
    }

    #[test]
    fn the_saved_link_reads_back_and_never_prints_the_code() {
        let link = LanLink {
            code: LanCode::generate().unwrap(),
            address: Some("http://192.168.1.20:8790".into()),
            name: None,
        };
        let back = LanLink::parse(&link.to_json()).unwrap();
        assert_eq!((&back.code, &back.address), (&link.code, &link.address));
        assert!(!back.is_host());
        assert_eq!(shown(&back).as_deref(), Some("192.168.1.20"));
        assert!(!format!("{link:?}").contains(&link.code.display()));
        assert!(LanLink::parse("{}").is_none());
    }
}
