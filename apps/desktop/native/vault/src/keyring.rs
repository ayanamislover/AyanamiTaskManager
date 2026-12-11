//! `keyring.dpapi` 的明文（规格 §3.2）：JCS 的 JSON `{"v": 1, "lk": [{"ver", "key"}], …}`。
//!
//! - keyring 只是钥匙仓库，**不决定哪一把在用**：在用的 LK 只看库里的 `vault_local.lk_active`。
//! - `lk` 保留全部版本（同一台电脑恢复旧备份要用旧 LK）；新版本号 = 已有的最大 `ver` + 1，未激活的也算，永不复用。
//! - `v`、`lk` 以外的顶层字段（`id`、`vk`、`rauth` 与以后的字段）属于第 II 部分（§0.1 E4）：读入后原样写回，
//!   不解释。

use serde_json::{Map, Value};
use std::fmt;
use zeroize::Zeroize;

use crate::VaultError;
use crate::json;
use crate::limits::{KEY_BYTES, KEYRING_PLAIN_MAX, VAULT_FORMAT};
use crate::plain::{
    Sink, b64url_decode_secret, b64url_write, jcs_string, jcs_value, scrub_json, sized,
};
use crate::secret::{Key32, SecretBytes};

/// keyring 明文的解析预算（评审 r3 P2-02）：整份不超过 [`KEYRING_PLAIN_MAX`]；E4 字段属于第 II 部分，深度与个数
/// 留足余量。
const KEYRING_JSON: json::Limits = json::Limits {
    input: KEYRING_PLAIN_MAX,
    depth: 32,
    string: KEYRING_PLAIN_MAX,
    number: 32,
    nodes: 131_072,
};

/// keyring 里的一把 LK。
#[derive(Debug)]
pub struct LkEntry {
    pub ver: u32,
    pub key: Key32,
}

/// E4 的顶层字段（`id`、`vk`、`rauth` 里有第 II 部分的钥匙）：原样保留、不解释，但按钥匙对待——不外显，
/// 离开作用域时抹掉全部字符串（评审 r1 P1-03）。
#[derive(Default)]
struct Rest(Map<String, Value>);

impl Drop for Rest {
    fn drop(&mut self) {
        self.0.values_mut().for_each(scrub_json);
    }
}

#[derive(Default)]
pub struct Keyring {
    /// 按 `ver` 升序，`ver` 不重复。
    lk: Vec<LkEntry>,
    /// E4：不认识的顶层字段，原样保留。
    rest: Rest,
}

/// 只列版本号与 E4 的字段名，不列任何钥匙与字段值。
impl fmt::Debug for Keyring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keyring")
            .field("lk_versions", &self.lk_versions())
            .field("other_fields", &self.other_fields())
            .finish()
    }
}

impl Keyring {
    /// 空 keyring（这台电脑还没有密钥库）。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 解析明文。`v` 不是 1、`lk` 缺失或格式不对、`ver` 重复或不是正整数、钥匙不是 32 字节 → 损坏。
    ///
    /// 解析走会清零的 [`json::parse`]（评审 r2 P1-03）：字符串不经 serde_json 的临时缓冲，解析到一半失败时已经解出的
    /// 部分随它抹掉；解析成功后整份交给会清零的 [`Rest`] 持有，之后任何一步失败都随它抹掉，成功时留作 E4。
    pub fn parse(plain: &SecretBytes) -> Result<Self, VaultError> {
        let mut doc =
            json::parse(plain.expose_secret(), &KEYRING_JSON).map_err(|_| VaultError::Corrupt)?;
        let mut parsed = match &mut *doc {
            Value::Object(map) => Rest(std::mem::take(map)),
            _ => return Err(VaultError::Corrupt),
        };
        if parsed.0.get("v").and_then(Value::as_u64) != Some(u64::from(VAULT_FORMAT)) {
            return Err(VaultError::Corrupt);
        }
        parsed.0.remove("v");
        let lk = parsed
            .0
            .remove("lk")
            .map(|lk| Rest(Map::from_iter([("lk".to_owned(), lk)])));
        let Some(Value::Array(items)) = lk.as_ref().map(|l| &l.0["lk"]) else {
            return Err(VaultError::Corrupt);
        };
        let mut entries: Vec<LkEntry> = Vec::with_capacity(items.len());
        // 版本号去重用集合（评审 r3：逐项线性查找在大量 LK 时是平方的）。
        let mut seen = std::collections::BTreeSet::new();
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
                .and_then(b64url_decode_secret)
                .filter(|k| k.len() == KEY_BYTES)
                .ok_or(VaultError::Corrupt)?;
            if !seen.insert(ver) {
                return Err(VaultError::Corrupt);
            }
            let mut bytes = [0u8; KEY_BYTES];
            bytes.copy_from_slice(key.expose_secret());
            entries.push(LkEntry {
                ver,
                key: Key32::from_bytes(bytes),
            });
            bytes.zeroize();
        }
        entries.sort_by_key(|e| e.ver);
        Ok(Self {
            lk: entries,
            rest: parsed,
        })
    }

    /// JCS 明文，两遍写进大小正好的会清零的缓冲区（[`sized`]）：钥匙与 E4 字段不经中间 `String`，也不因扩容留下
    /// 没清零的旧分配。
    pub fn to_plain(&self) -> Result<SecretBytes, VaultError> {
        let mut keys: Vec<&str> = self.rest.0.keys().map(String::as_str).collect();
        keys.push("lk");
        keys.push("v");
        // JCS：对象键按 UTF-16 码元排序。
        keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let version = VAULT_FORMAT.to_string();
        Ok(sized(|out: &mut dyn Sink| {
            out.put(b"{");
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.put(b",");
                }
                jcs_string(out, key);
                out.put(b":");
                match *key {
                    "v" => out.put(version.as_bytes()),
                    "lk" => {
                        out.put(b"[");
                        for (j, e) in self.lk.iter().enumerate() {
                            if j > 0 {
                                out.put(b",");
                            }
                            out.put(b"{\"key\":\"");
                            b64url_write(out, e.key.expose_secret());
                            out.put(b"\",\"ver\":");
                            out.put(e.ver.to_string().as_bytes());
                            out.put(b"}");
                        }
                        out.put(b"]");
                    }
                    other => jcs_value(out, &self.rest.0[other]),
                }
            }
            out.put(b"}");
        }))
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
        self.rest.0.keys().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// E4 的哨兵不出现在 `Debug` 里；写出的明文一次分配、大小正好；解析成功（随后析构）、语义拒绝（`v` 不对）、
    /// JSON 语法错误三条路径上，装过哨兵的那块内存在释放前都被写成全零（评审 r2 P2-02：观察内存本身，不数析构）。
    #[test]
    fn e4_fields_are_redacted_and_scrubbed() {
        let key = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE";
        const VK: &str = "E4-SENTINEL-vk-0123456789";
        const SK: &str = "E4-SENTINEL-sk-01234567890123";
        let good = format!(
            r#"{{"v":1,"lk":[{{"ver":1,"key":"{key}"}}],"vk":[{{"key":"{VK}"}}],"id":{{"sk":"{SK}"}}}}"#
        );
        let k = Keyring::parse(&plain(&good)).unwrap();
        let shown = format!("{k:?}");
        assert!(
            !shown.contains("E4-SENTINEL") && !shown.contains(key),
            "{shown}"
        );
        assert!(
            shown.contains("lk_versions: [1]") && shown.contains("\"vk\""),
            "{shown}"
        );
        let out = k.to_plain().unwrap();
        assert_eq!(out.capacity(), out.len());
        drop(out);
        drop(k);

        let semantic = good.replace(r#""v":1"#, r#""v":9"#);
        // 最后一个 `}` 换成 `,`：整份读到末尾才发现不合格，此前解出的字符串都在半成品里。
        let syntax = format!("{},", &good[..good.len() - 1]);
        for (name, run) in [
            (
                "success",
                Box::new(|| drop(Keyring::parse(&plain(&good)).unwrap())) as Box<dyn FnOnce()>,
            ),
            (
                "semantic",
                Box::new(|| assert!(Keyring::parse(&plain(&semantic)).is_err())),
            ),
            (
                "syntax",
                Box::new(|| assert!(Keyring::parse(&plain(&syntax)).is_err())),
            ),
        ] {
            crate::plain::observe::start();
            run();
            let seen = crate::plain::observe::finish();
            let sizes: Vec<usize> = seen.iter().map(Vec::len).collect();
            assert!(
                sizes.contains(&VK.len())
                    && sizes.contains(&SK.len())
                    && sizes.contains(&key.len()),
                "{name}: {sizes:?}"
            );
            assert!(
                seen.iter().all(|b| b.iter().all(|&x| x == 0)),
                "{name}: a scrubbed string still holds data"
            );
        }
    }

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

    /// 评审 r3 P2-02：解析本身也按 `KEYRING_PLAIN_MAX` 设预算（不依赖读文件的那一层）。
    #[test]
    fn the_parser_has_its_own_size_budget() {
        let key = "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE";
        let head = format!(r#"{{"lk":[{{"key":"{key}","ver":1}}],"v":1,"pad":""#);
        let fill = KEYRING_PLAIN_MAX - head.len() - 2;
        let exact = format!("{head}{}\"}}", "x".repeat(fill));
        assert!(Keyring::parse(&plain(&exact)).is_ok());
        let over = format!("{head}{}\"}}", "x".repeat(fill + 1));
        assert!(matches!(
            Keyring::parse(&plain(&over)),
            Err(VaultError::Corrupt)
        ));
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
