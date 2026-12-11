//! 机器空间文档的公共读写（§5 开头）：每种文档的明文带 `"v": 1` 与 `"k": 种类`。
//!
//! - `v` 不认识：先用 [`version`] 判断，由调用方按 §6.17 处理（可变文档停止同步并提示升级；批按 `LEVEL`
//!   暂存；分区停止使用这一代清单）。各 `parse` 只认 `v = 1`，其余是 SCHEMA_INVALID。
//! - 同 `v` 下不认识的字段**保留**（[`Obj::rest`]），可变文档重写时原样带回，不报错。
//! - 数一律是非负的安全整数（≤ 2⁵³ − 1）；`1.0` 与 JS 一样算 1。

use serde_json::{Map, Value};

use crate::Result;
use crate::desk::ids::Rev;
use crate::desk::limits::MAX_Q;
use crate::encoding::js_len;
use crate::error::{SyncError, SyncErrorCode as C};

pub(crate) fn bad(what: impl Into<String>) -> SyncError {
    SyncError::with(C::SchemaInvalid, what)
}

/// 文档的 `v`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// `v = 1`，本程序认识。
    Known,
    /// 是个非负整数但不是 1：更新的程序写的（§6.17）。
    Unknown(u64),
}

/// 读 `v`：不是对象、没有 `v`、`v` 不是非负整数都是 SCHEMA_INVALID。
pub fn version(value: &Value) -> Result<Version> {
    let v = value
        .as_object()
        .and_then(|m| m.get("v"))
        .and_then(uint)
        .ok_or_else(|| bad("v"))?;
    Ok(if v == 1 {
        Version::Known
    } else {
        Version::Unknown(v)
    })
}

/// 非负安全整数（`1.0` 算 1）。
pub(crate) fn uint(v: &Value) -> Option<u64> {
    if let Some(u) = v.as_u64() {
        return (u <= MAX_Q).then_some(u);
    }
    let f = v.as_f64()?;
    (f >= 0.0 && f.fract() == 0.0 && f <= MAX_Q as f64).then_some(f as u64)
}

/// 一个明文对象的逐字段读取；读过的字段记下来，剩下的就是不认识的（[`Obj::rest`]）。
pub(crate) struct Obj<'a> {
    map: &'a Map<String, Value>,
    used: Vec<&'static str>,
    what: &'static str,
}

impl<'a> Obj<'a> {
    /// 顶层文档：核对 `v = 1` 与 `k`。
    pub fn doc(value: &'a Value, kind: &'static str) -> Result<Obj<'a>> {
        let mut o = Obj::of(value, kind)?;
        if o.uint("v")? != 1 {
            return Err(bad(format!("{kind}: v")));
        }
        if o.str("k")? != kind {
            return Err(bad(format!("{kind}: k")));
        }
        Ok(o)
    }

    /// 嵌套对象。
    pub fn of(value: &'a Value, what: &'static str) -> Result<Obj<'a>> {
        let map = value.as_object().ok_or_else(|| bad(what))?;
        Ok(Obj {
            map,
            used: Vec::new(),
            what,
        })
    }

    fn err(&self, field: &str) -> SyncError {
        bad(format!("{}.{field}", self.what))
    }

    pub fn opt(&mut self, k: &'static str) -> Option<&'a Value> {
        self.used.push(k);
        self.map.get(k)
    }

    pub fn get(&mut self, k: &'static str) -> Result<&'a Value> {
        self.opt(k).ok_or_else(|| self.err(k))
    }

    pub fn str(&mut self, k: &'static str) -> Result<&'a str> {
        self.get(k)?.as_str().ok_or_else(|| self.err(k))
    }

    /// UTF-16 长度在 `min..=max` 的字符串。
    pub fn text(&mut self, k: &'static str, min: usize, max: usize) -> Result<String> {
        let s = self.str(k)?;
        if (min..=max).contains(&js_len(s)) {
            Ok(s.to_owned())
        } else {
            Err(self.err(k))
        }
    }

    /// 满足格式的字符串。
    pub fn pat(&mut self, k: &'static str, ok: impl Fn(&str) -> bool) -> Result<String> {
        let s = self.str(k)?;
        if ok(s) {
            Ok(s.to_owned())
        } else {
            Err(self.err(k))
        }
    }

    pub fn uint(&mut self, k: &'static str) -> Result<u64> {
        let v = self.get(k)?;
        uint(v).ok_or_else(|| self.err(k))
    }

    pub fn bool(&mut self, k: &'static str) -> Result<bool> {
        self.get(k)?.as_bool().ok_or_else(|| self.err(k))
    }

    pub fn rev(&mut self, k: &'static str) -> Result<Rev> {
        let s = self.str(k)?;
        Rev::parse(s).map_err(|_| self.err(k))
    }

    /// `rev` 或 `null`。
    pub fn rev_or_null(&mut self, k: &'static str) -> Result<Option<Rev>> {
        match self.get(k)? {
            Value::Null => Ok(None),
            Value::String(s) => Rev::parse(s).map(Some).map_err(|_| self.err(k)),
            _ => Err(self.err(k)),
        }
    }

    pub fn array(&mut self, k: &'static str) -> Result<&'a Vec<Value>> {
        self.get(k)?.as_array().ok_or_else(|| self.err(k))
    }

    pub fn object(&mut self, k: &'static str) -> Result<&'a Map<String, Value>> {
        self.get(k)?.as_object().ok_or_else(|| self.err(k))
    }

    /// 没读过的字段（不认识的），原样保留。
    pub fn rest(&self) -> Map<String, Value> {
        self.map
            .iter()
            .filter(|(k, _)| !self.used.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// 把保留的字段接在已知字段后面（已知字段优先，不被保留字段覆盖）。
pub(crate) fn with_rest(mut map: Map<String, Value>, rest: &Map<String, Value>) -> Value {
    for (k, v) in rest {
        if !map.contains_key(k) {
            map.insert(k.clone(), v.clone());
        }
    }
    Value::Object(map)
}

/// 紧凑 JSON 的 UTF-8（字段按插入顺序；`serde_json` 开了 `preserve_order`）。
pub(crate) fn compact(value: &Value) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| bad("明文"))
}
