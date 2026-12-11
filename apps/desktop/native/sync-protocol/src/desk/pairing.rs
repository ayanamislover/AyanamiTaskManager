//! 多台电脑之间的配对码 `atmd1:`（§5.2）：`atmd1:` + base64url(UTF-8(JSON))，字段按 `v u a t s k n x` 的顺序写
//! （与手机的 `atm1:` 同一写法，多一个过期时间 `x`）。
//!
//! - **严格**：多出或缺少字段、`v ≠ 1` 一律 PAIRING_CODE_INVALID；
//! - `x`（Unix 毫秒）已过：PAIRING_CODE_EXPIRED。它只防误用旧码，不是安全边界；
//! - 多机入口收到手机的 `atm1:`：PAIRING_CODE_WRONG_PURPOSE（手机入口收到 `atmd1:` 同理，见 `crate::pairing`）；
//! - 中继地址规范化沿用手机的 [`normalize_relay_url`]，其余字段的格式也与手机配对码相同。

use serde_json::{Value, json};

use crate::Result;
use crate::crypto::decode_space_secret;
use crate::desk::limits::{PAIRING_PREFIX, PAIRING_TTL};
use crate::encoding::{from_base64url, from_utf8_js, js_is_whitespace, to_base64url};
use crate::error::{SyncError, SyncErrorCode as C};
use crate::pairing::{PAIRING_PREFIX as PHONE_PREFIX, normalize_relay_url};
use crate::schema::{Fields, PAIRING_PAYLOAD, check};

const FIELDS: [&str; 8] = ["v", "u", "a", "t", "s", "k", "n", "x"];

/// 配对码里的内容。`relay_token` 与 `space_secret` 是秘密，`Debug` 不打印。
#[derive(Clone, PartialEq, Eq)]
pub struct DeskPairing {
    pub relay_url: String,
    pub app_id: String,
    pub relay_token: String,
    pub space_id: String,
    /// 空间密钥，base64url 的 32 字节。
    pub space_secret: String,
    /// 生成配对码的电脑名。
    pub host_name: String,
    /// 过期时间（Unix 毫秒）。
    pub expires_at_ms: u64,
}

impl std::fmt::Debug for DeskPairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeskPairing")
            .field("relay_url", &self.relay_url)
            .field("app_id", &self.app_id)
            .field("space_id", &self.space_id)
            .field("host_name", &self.host_name)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

/// 现在生成的码的过期时间：`now + PAIRING_TTL`。
pub fn expiry_from(now_ms: u64) -> u64 {
    now_ms.saturating_add(PAIRING_TTL.as_millis() as u64)
}

fn invalid(detail: &str) -> SyncError {
    SyncError::with(C::PairingCodeInvalid, detail)
}

impl DeskPairing {
    fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "u": self.relay_url,
            "a": self.app_id,
            "t": self.relay_token,
            "s": self.space_id,
            "k": self.space_secret,
            "n": self.host_name,
            "x": self.expires_at_ms,
        })
    }
}

/// 生成配对码。字段不合格时报 PAIRING_CODE_INVALID。
pub fn encode(pairing: &DeskPairing) -> Result<String> {
    let mut p = pairing.clone();
    p.relay_url = normalize_relay_url(&p.relay_url)?;
    let value = p.to_json();
    validate(&value)?;
    let text = serde_json::to_string(&value).map_err(|_| invalid("字段不全或格式不对"))?;
    Ok(format!("{PAIRING_PREFIX}{}", to_base64url(text.as_bytes())))
}

/// 解析配对码（容忍复制时带进来的空白与换行），`now_ms` 用来判断过期。
pub fn decode(code: &str, now_ms: u64) -> Result<DeskPairing> {
    let compact: String = code.chars().filter(|c| !js_is_whitespace(*c)).collect();
    let Some(body) = compact.strip_prefix(PAIRING_PREFIX) else {
        if compact.starts_with(PHONE_PREFIX) {
            return Err(SyncError::with(
                C::PairingCodeWrongPurpose,
                "这是手机配对码",
            ));
        }
        return Err(invalid("应以 atmd1: 开头"));
    };
    let parsed = from_base64url(body)
        .and_then(|bytes| from_utf8_js(&bytes).and_then(|s| serde_json::from_str::<Value>(s).ok()))
        .ok_or_else(|| invalid("内容不完整"))?;
    let pairing = validate(&parsed)?;
    if now_ms >= pairing.expires_at_ms {
        return Err(SyncError::new(C::PairingCodeExpired));
    }
    Ok(pairing)
}

/// 字段恰好是那八个；共有的七个按手机配对码的格式核对；`x` 是非负安全整数。
fn validate(value: &Value) -> Result<DeskPairing> {
    let map = value
        .as_object()
        .ok_or_else(|| invalid("字段不全或格式不对"))?;
    if map.len() != FIELDS.len() || !FIELDS.iter().all(|f| map.contains_key(*f)) {
        return Err(invalid("字段不全或格式不对"));
    }
    let mut shared = map.clone();
    let x = shared.remove("x").and_then(|x| crate::desk::wire::uint(&x));
    let (Some(x), Some(checked)) = (x, check(&PAIRING_PAYLOAD, &Value::Object(shared))) else {
        return Err(invalid("字段不全或格式不对"));
    };
    let f = Fields::of(&checked).ok_or_else(|| invalid("字段不全或格式不对"))?;
    let field = |k: &str| f.str(k).unwrap_or_default().to_owned();
    decode_space_secret(&field("k")).map_err(|_| invalid("空间密钥长度不对"))?;
    Ok(DeskPairing {
        relay_url: normalize_relay_url(&field("u"))?,
        app_id: field("a"),
        relay_token: field("t"),
        space_id: field("s"),
        space_secret: field("k"),
        host_name: field("n"),
        expires_at_ms: x,
    })
}
