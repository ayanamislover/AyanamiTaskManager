//! 小文档（§5.4～§5.6、§5.13、§5.14）：设备文档、代码占位、项目清单、领取文档、撤销与迁出标记。
//!
//! 可变的（设备、项目清单、领取）明文不超过 `MUTABLE_MAX_PLAINTEXT`，单片；不认识的字段原样保留。

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::Result;
use crate::desk::ids::{Hlc, Inc, StreamId, check_site};
use crate::desk::keys::Scope;
use crate::desk::limits::{CLAIM_LEASE, DEVICE_WANT_MAX, MUTABLE_MAX_PLAINTEXT};
use crate::desk::wire::{Obj, bad, compact, uint, with_rest};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::keys::is_project_code;

fn timestamp(s: &str) -> bool {
    (1..=64).contains(&s.len())
}

fn non_empty_128(s: &str) -> bool {
    (1..=128).contains(&crate::encoding::js_len(s))
}

/// 可变文档的明文，超过上限是 OBJECT_TOO_LARGE。
fn mutable_plaintext(value: &Value) -> Result<Vec<u8>> {
    let bytes = compact(value)?;
    if bytes.len() > MUTABLE_MAX_PLAINTEXT {
        return Err(SyncError::new(C::ObjectTooLarge));
    }
    Ok(bytes)
}

/// 「请求补发」的一项：`{p: P 或 "kb", u: unit_key}`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantItem {
    pub scope: Scope,
    pub unit_key: String,
    /// 同版本不认识的字段，重写时原样带回。
    pub extra: Map<String, Value>,
}

/// 设备文档 `<D>/dev/<deviceId>`：只由该机器写，每 `DEVICE_DOC_EVERY` 写一次。
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceDoc {
    pub site: u16,
    pub inc: Inc,
    /// 每个已订阅项目（知识库 `kb`）每条流的连续已应用前缀。
    pub applied: BTreeMap<Scope, BTreeMap<StreamId, u64>>,
    /// 最多 `DEVICE_WANT_MAX` 条。
    pub want: Vec<WantItem>,
    pub extra: Map<String, Value>,
}

impl DeviceDoc {
    pub fn parse(value: &Value) -> Result<DeviceDoc> {
        let mut o = Obj::doc(value, "dev")?;
        let site = check_site(o.uint("site")?)?;
        let inc = Inc::parse(o.str("inc")?)?;
        let mut applied = BTreeMap::new();
        for (scope, streams) in o.object("applied")? {
            let streams = streams.as_object().ok_or_else(|| bad("dev.applied"))?;
            let mut per = BTreeMap::new();
            for (s, q) in streams {
                per.insert(
                    StreamId::parse(s)?,
                    uint(q).ok_or_else(|| bad("dev.applied"))?,
                );
            }
            applied.insert(
                Scope::from_label(scope).map_err(|_| bad("dev.applied"))?,
                per,
            );
        }
        let want_raw = o.array("want")?;
        if want_raw.len() > DEVICE_WANT_MAX {
            return Err(bad("dev.want"));
        }
        let want = want_raw
            .iter()
            .map(|w| {
                let mut wo = Obj::of(w, "dev.want[]")?;
                Ok(WantItem {
                    scope: Scope::from_label(wo.str("p")?).map_err(|_| bad("dev.want"))?,
                    unit_key: wo.text("u", 1, 2000)?,
                    extra: wo.rest(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(DeviceDoc {
            site,
            inc,
            applied,
            want,
            extra: o.rest(),
        })
    }

    pub fn to_json(&self) -> Value {
        let applied: Map<String, Value> = self
            .applied
            .iter()
            .map(|(scope, streams)| {
                let per: Map<String, Value> = streams
                    .iter()
                    .map(|(s, q)| (s.to_string(), json!(q)))
                    .collect();
                (scope.label().to_owned(), Value::Object(per))
            })
            .collect();
        let want: Vec<Value> = self
            .want
            .iter()
            .map(|w| {
                let mut wm = Map::new();
                wm.insert("p".into(), json!(w.scope.label()));
                wm.insert("u".into(), json!(w.unit_key));
                with_rest(wm, &w.extra)
            })
            .collect();
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("dev"));
        m.insert("site".into(), json!(self.site));
        m.insert("inc".into(), json!(self.inc.to_string()));
        m.insert("applied".into(), Value::Object(applied));
        m.insert("want".into(), Value::Array(want));
        with_rest(m, &self.extra)
    }

    /// 明文；`want` 超过 `DEVICE_WANT_MAX` 条时拒绝（调用方不登记多出的并提示）。
    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        if self.want.len() > DEVICE_WANT_MAX {
            return Err(bad("dev.want"));
        }
        mutable_plaintext(&self.to_json())
    }
}

/// 代码占位 `<D>/code/<C>`：不可变（CAS 0）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeDoc {
    pub project: String,
    pub code: String,
}

impl CodeDoc {
    pub fn parse(value: &Value) -> Result<CodeDoc> {
        let mut o = Obj::doc(value, "code")?;
        Ok(CodeDoc {
            project: o.pat("project", non_empty_128)?,
            code: o.pat("code", is_project_code)?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({ "v": 1, "k": "code", "project": self.project, "code": self.code })
    }
}

/// 项目清单 `<D>/p/<P>/m`：可变、单片。原机器 CAS 0 新建；之后只有「从云端删除项目」改 `deleted`。
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectManifest {
    pub id: String,
    pub code: String,
    pub home: u16,
    pub deleted: bool,
    pub extra: Map<String, Value>,
}

impl ProjectManifest {
    pub fn parse(value: &Value) -> Result<ProjectManifest> {
        let mut o = Obj::doc(value, "m")?;
        Ok(ProjectManifest {
            id: o.pat("id", non_empty_128)?,
            code: o.pat("code", is_project_code)?,
            home: check_site(o.uint("home")?)?,
            deleted: o.bool("deleted")?,
            extra: o.rest(),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("m"));
        m.insert("id".into(), json!(self.id));
        m.insert("code".into(), json!(self.code));
        m.insert("home".into(), json!(self.home));
        m.insert("deleted".into(), json!(self.deleted));
        with_rest(m, &self.extra)
    }

    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        mutable_plaintext(&self.to_json())
    }
}

/// 领取文档 `<D>/p/<P>/k/<E>`：可变、单片。有效性只看中继的 `updated_at`（[`claim_is_live`]）。
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimDoc {
    pub site: u16,
    pub inc: Inc,
    pub session: String,
    pub op: String,
    pub hlc: Hlc,
    pub extra: Map<String, Value>,
}

impl ClaimDoc {
    pub fn parse(value: &Value) -> Result<ClaimDoc> {
        let mut o = Obj::doc(value, "k")?;
        Ok(ClaimDoc {
            site: check_site(o.uint("site")?)?,
            inc: Inc::parse(o.str("inc")?)?,
            session: o.pat("session", non_empty_128)?,
            op: o.pat("op", non_empty_128)?,
            hlc: Hlc::parse(o.str("hlc")?)?,
            extra: o.rest(),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("v".into(), json!(1));
        m.insert("k".into(), json!("k"));
        m.insert("site".into(), json!(self.site));
        m.insert("inc".into(), json!(self.inc.to_string()));
        m.insert("session".into(), json!(self.session));
        m.insert("op".into(), json!(self.op));
        m.insert("hlc".into(), json!(self.hlc.to_string()));
        with_rest(m, &self.extra)
    }

    pub fn to_plaintext(&self) -> Result<Vec<u8>> {
        mutable_plaintext(&self.to_json())
    }
}

/// 领取是否仍有效：`updated_at + CLAIM_LEASE > 当前中继时间`（§6.12，毫秒）。
pub fn claim_is_live(updated_at_ms: u64, relay_now_ms: u64) -> bool {
    updated_at_ms.saturating_add(duration_ms(CLAIM_LEASE)) > relay_now_ms
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// 撤销标记 `<D>/revoked`：CAS 0，用旧密钥加密。只是停止信号，内容不被信任。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedDoc {
    pub by: u16,
    pub site: u16,
    pub at: String,
}

impl RevokedDoc {
    pub fn parse(value: &Value) -> Result<RevokedDoc> {
        let mut o = Obj::doc(value, "revoked")?;
        Ok(RevokedDoc {
            by: check_site(o.uint("by")?)?,
            site: check_site(o.uint("site")?)?,
            at: o.pat("at", timestamp)?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({ "v": 1, "k": "revoked", "by": self.by, "site": self.site, "at": self.at })
    }
}

/// 迁出标记 `<D>/moved/<site>`：CAS 0。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedDoc {
    pub at: String,
}

impl MovedDoc {
    pub fn parse(value: &Value) -> Result<MovedDoc> {
        let mut o = Obj::doc(value, "moved")?;
        Ok(MovedDoc {
            at: o.pat("at", timestamp)?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({ "v": 1, "k": "moved", "at": self.at })
    }
}
