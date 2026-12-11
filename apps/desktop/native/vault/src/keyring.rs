//! `keyring.dpapi` 的明文（规格 §3.2）：JCS 的 JSON `{"v": 1, "lk": [{"ver", "key"}], …}`。
//!
//! - keyring 只是钥匙仓库，**不决定哪一把在用**：在用的 LK 只看库里的 `vault_local.lk_active`。
//! - `lk` 保留全部版本（同一台电脑恢复旧备份要用旧 LK）；新版本号 = 已有的最大 `ver` + 1，未激活的也算，永不复用。
//! - `v`、`lk` 以外的顶层字段（`id`、`vk`、`rauth` 与以后的字段）属于第 II 部分（§0.1 E4）：读入后原样写回，
//!   不解释。

use serde_json::{Map, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::VaultError;
use crate::codec::{from_base64url, to_base64url};
use crate::limits::{KEY_BYTES, VAULT_FORMAT};
use crate::secret::{Key32, SecretBytes};

/// keyring 里的一把 LK。
#[derive(Debug)]
pub struct LkEntry {
    pub ver: u32,
    pub key: Key32,
}

#[derive(Debug, Default)]
pub struct Keyring {
    /// 按 `ver` 升序，`ver` 不重复。
    lk: Vec<LkEntry>,
    /// E4：不认识的顶层字段，原样保留（`id`、`vk`、`rauth` 里有第 II 部分的钥匙）。
    rest: Map<String, Value>,
}

impl Keyring {
    /// 空 keyring（这台电脑还没有密钥库）。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 解析明文。`v` 不是 1、`lk` 缺失或格式不对、`ver` 重复或不是正整数、钥匙不是 32 字节 → 损坏。
    pub fn parse(plain: &SecretBytes) -> Result<Self, VaultError> {
        let Ok(Value::Object(mut map)) = serde_json::from_slice::<Value>(plain.expose_secret())
        else {
            return Err(VaultError::Corrupt);
        };
        let v = map.remove("v");
        let lk = map.remove("lk");
        let result = (|| {
            if v.as_ref().and_then(Value::as_u64) != Some(u64::from(VAULT_FORMAT)) {
                return Err(VaultError::Corrupt);
            }
            let Some(Value::Array(items)) = &lk else {
                return Err(VaultError::Corrupt);
            };
            let mut entries: Vec<LkEntry> = Vec::with_capacity(items.len());
            for item in items {
                let Value::Object(fields) = item else {
                    return Err(VaultError::Corrupt);
                };
                if fields.len() != 2 {
                    return Err(VaultError::Corrupt);
                }
                let ver = fields
                    .get("ver")
                    .and_then(Value::as_u64)
                    .filter(|&n| n >= 1)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or(VaultError::Corrupt)?;
                let key = fields
                    .get("key")
                    .and_then(Value::as_str)
                    .and_then(from_base64url)
                    .map(Zeroizing::new)
                    .ok_or(VaultError::Corrupt)?;
                let key: [u8; KEY_BYTES] = key[..].try_into().map_err(|_| VaultError::Corrupt)?;
                if entries.iter().any(|e| e.ver == ver) {
                    return Err(VaultError::Corrupt);
                }
                entries.push(LkEntry {
                    ver,
                    key: Key32::from_bytes(key),
                });
            }
            entries.sort_by_key(|e| e.ver);
            Ok(entries)
        })();
        // 解析时 serde_json 把钥匙的 base64 复制进了 `String`：用完抹掉。
        if let Some(mut lk) = lk {
            scrub(&mut lk);
        }
        Ok(Self {
            lk: result?,
            rest: map,
        })
    }

    /// JCS 明文。钥匙只写进会清零的缓冲区。
    pub fn to_plain(&self) -> Result<SecretBytes, VaultError> {
        let mut keys: Vec<&str> = self.rest.keys().map(String::as_str).collect();
        keys.push("lk");
        keys.push("v");
        // JCS：对象键按 UTF-16 码元排序。
        keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let mut out = Vec::new();
        out.push(b'{');
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(jcs(&Value::String((*key).to_owned()))?.as_bytes());
            out.push(b':');
            match *key {
                "v" => out.extend_from_slice(VAULT_FORMAT.to_string().as_bytes()),
                "lk" => {
                    out.push(b'[');
                    for (j, e) in self.lk.iter().enumerate() {
                        if j > 0 {
                            out.push(b',');
                        }
                        let b64 = Zeroizing::new(to_base64url(e.key.expose_secret()));
                        out.extend_from_slice(b"{\"key\":\"");
                        out.extend_from_slice(b64.as_bytes());
                        out.extend_from_slice(format!("\",\"ver\":{}}}", e.ver).as_bytes());
                    }
                    out.push(b']');
                }
                other => out.extend_from_slice(jcs(&self.rest[other])?.as_bytes()),
            }
        }
        out.push(b'}');
        Ok(SecretBytes::new(out))
    }

    /// `ver` 这一版 LK；没有为 `None`。
    pub fn lk(&self, ver: u32) -> Option<&Key32> {
        self.lk.iter().find(|e| e.ver == ver).map(|e| &e.key)
    }

    /// 全部 LK 版本，升序。
    pub fn lk_versions(&self) -> Vec<u32> {
        self.lk.iter().map(|e| e.ver).collect()
    }

    /// 下一个 LK 版本号：已有的最大 `ver` + 1（未激活的也算）；空的是 1。
    pub fn next_lk_ver(&self) -> u32 {
        self.lk.last().map_or(1, |e| e.ver + 1)
    }

    /// 加一把新 LK，返回它的版本号。只改内存；落盘由调用方经 [`crate::keyfile::KeyringFile::save`]。
    pub fn add_lk(&mut self, key: Key32) -> u32 {
        let ver = self.next_lk_ver();
        self.lk.push(LkEntry { ver, key });
        ver
    }

    /// E4 的顶层字段名（诊断与用例用；不暴露值）。
    pub fn other_fields(&self) -> Vec<&str> {
        self.rest.keys().map(String::as_str).collect()
    }
}

fn jcs(value: &Value) -> Result<String, VaultError> {
    atm_sync_protocol::jcs::to_string(value).map_err(|_| VaultError::Corrupt)
}

/// 抹掉 JSON 值里全部字符串的内容。
fn scrub(value: &mut Value) {
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(scrub),
        Value::Object(map) => map.values_mut().for_each(scrub),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> SecretBytes {
        SecretBytes::new(text.as_bytes().to_vec())
    }

    #[test]
    fn versions_only_grow_and_are_never_reused() {
        let mut k = Keyring::empty();
        assert_eq!(k.next_lk_ver(), 1);
        assert_eq!(k.add_lk(Key32::from_bytes([1; 32])), 1);
        assert_eq!(k.add_lk(Key32::from_bytes([2; 32])), 2);
        let back = Keyring::parse(&k.to_plain().unwrap()).unwrap();
        assert_eq!(back.lk_versions(), vec![1, 2]);
        assert_eq!(back.lk(2).unwrap().expose_secret(), &[2; 32]);
        assert_eq!(back.next_lk_ver(), 3);
    }

    /// E4：`v`、`lk` 以外的顶层字段原样写回；输出是 JCS（键排序）。
    #[test]
    fn unknown_top_level_fields_survive_a_round_trip() {
        let text = r#"{"vk":[{"e":0,"key":"AAAA","space":"s"}],"v":1,"id":null,"lk":[{"ver":3,"key":"QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE"}],"zz":{"b":1,"a":[1,"x"]}}"#;
        let k = Keyring::parse(&plain(text)).unwrap();
        assert_eq!(k.other_fields().len(), 3);
        let out = k.to_plain().unwrap();
        assert_eq!(
            std::str::from_utf8(out.expose_secret()).unwrap(),
            r#"{"id":null,"lk":[{"key":"QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE","ver":3}],"v":1,"vk":[{"e":0,"key":"AAAA","space":"s"}],"zz":{"a":[1,"x"],"b":1}}"#
        );
        assert_eq!(k.next_lk_ver(), 4);
    }

    #[test]
    fn malformed_keyrings_are_corrupt() {
        let key = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE";
        for bad in [
            "[]".to_owned(),
            r#"{"lk":[]}"#.to_owned(),
            r#"{"v":2,"lk":[]}"#.to_owned(),
            r#"{"v":1}"#.to_owned(),
            format!(r#"{{"v":1,"lk":[{{"ver":0,"key":"{key}"}}]}}"#),
            r#"{"v":1,"lk":[{"ver":1,"key":"QUFB"}]}"#.to_owned(),
            format!(r#"{{"v":1,"lk":[{{"ver":1,"key":"{key}"}},{{"ver":1,"key":"{key}"}}]}}"#),
            format!(r#"{{"v":1,"lk":[{{"ver":1,"key":"{key}","x":1}}]}}"#),
        ] {
            assert!(
                matches!(Keyring::parse(&plain(&bad)), Err(VaultError::Corrupt)),
                "{bad}"
            );
        }
    }
}
