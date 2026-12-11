//! 本机条目密文（规格 §4.1 `K_local`、§4.2、§4.3「本机条目」、§4.4）。
//!
//! - `K_local = HKDF-SHA256(LK, salt "atm-vault-local/v1", info "item")`；
//! - AAD = `lp("vault-local-item/1", 条目 ID, lk_ver, kind)`，全部取自库里同一行，解密前可得；
//! - 明文 = JCS `{"note": 备注, "v": 1, "value": b64url(值字节)}`；
//! - AES-256-GCM，nonce 12 字节系统随机、每次加密新取；库里存 `nonce` 与 `cipher = ciphertext ‖ tag`。
//!
//! 历史行用同一格式、同一 AAD（条目 ID 是原条目的 ID）。

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use serde::Deserialize;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::VaultError;
use crate::codec::{Field, from_base64url, lp, to_base64url};
use crate::limits::{NONCE_BYTES, TAG_BYTES, VAULT_FORMAT};
use crate::secret::{Key32, SecretBytes};

const LOCAL_SALT: &str = "atm-vault-local/v1";
const LOCAL_INFO: &str = "item";
const LOCAL_AAD_TAG: &str = "vault-local-item/1";

/// 条目类型（`vault_items.kind`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Env,
    File,
}

impl Kind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Kind::Env => "env",
            Kind::File => "file",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "env" => Some(Kind::Env),
            "file" => Some(Kind::File),
            _ => None,
        }
    }
}

/// `K_local(LK)`。
pub fn k_local(lk: &Key32) -> Key32 {
    let hk = Hkdf::<Sha256>::new(Some(LOCAL_SALT.as_bytes()), lk.expose_secret());
    let mut okm = [0u8; 32];
    hk.expand(LOCAL_INFO.as_bytes(), &mut okm)
        .expect("32 bytes is a valid HKDF-SHA256 length");
    let key = Key32::from_bytes(okm);
    zeroize::Zeroize::zeroize(&mut okm);
    key
}

/// 本机条目的 AAD（§4.3）。
pub fn local_aad(item_id: &str, lk_ver: u32, kind: Kind) -> Vec<u8> {
    lp(&[
        Field::Str(LOCAL_AAD_TAG),
        Field::Str(item_id),
        Field::Uint(u64::from(lk_ver)),
        Field::Str(kind.as_str()),
    ])
}

/// 解密后的条目内容：值与备注。
#[derive(Debug)]
pub struct ItemPlain {
    pub value: SecretBytes,
    /// 备注也只在密文里（ADR-020 §2.2），同样不进日志；这里不清零，`note` 由调用方按普通文字处理。
    pub note: String,
}

/// 一份密封值（§4.2），拆成库里的两列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub nonce: Vec<u8>,
    /// `ciphertext ‖ tag`。
    pub cipher: Vec<u8>,
}

/// 明文 JSON（§4.4）。键按 JCS 排序：`note` < `v` < `value`；手写是为了明文只落在会清零的缓冲区里。
pub fn encode_plain(value: &[u8], note: &str) -> SecretBytes {
    let b64 = Zeroizing::new(to_base64url(value));
    let mut out = Vec::with_capacity(b64.len() + note.len() * 2 + 40);
    out.extend_from_slice(b"{\"note\":");
    jcs_string(&mut out, note);
    out.extend_from_slice(format!(",\"v\":{VAULT_FORMAT},\"value\":\"").as_bytes());
    out.extend_from_slice(b64.as_bytes());
    out.extend_from_slice(b"\"}");
    SecretBytes::new(out)
}

/// JCS 的字符串写法（RFC 8785 / 同步规格 §2.6）：只转义 `"`、`\` 与 U+0000～U+001F。
fn jcs_string(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{08}' => out.extend_from_slice(b"\\b"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\u{0c}' => out.extend_from_slice(b"\\f"),
            '\r' => out.extend_from_slice(b"\\r"),
            c if (c as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
            }
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlainDoc<'a> {
    note: String,
    v: u32,
    /// base64url 没有转义，借用明文缓冲区，不另复制一份。
    #[serde(borrow)]
    value: &'a str,
}

/// 解析明文 JSON；字段不全、多字段、`v` 不认识、值不是 base64url 都是损坏。
pub fn decode_plain(plain: &SecretBytes) -> Result<ItemPlain, VaultError> {
    let doc: PlainDoc<'_> =
        serde_json::from_slice(plain.expose_secret()).map_err(|_| VaultError::Corrupt)?;
    if doc.v != VAULT_FORMAT {
        return Err(VaultError::Corrupt);
    }
    let value = from_base64url(doc.value).ok_or(VaultError::Corrupt)?;
    Ok(ItemPlain {
        value: SecretBytes::new(value),
        note: doc.note,
    })
}

/// 用 `LK(lk_ver)` 加密一个条目值；nonce 从系统随机源取，取不到就拒绝（§4.1）。
pub fn seal_item(
    lk: &Key32,
    item_id: &str,
    lk_ver: u32,
    kind: Kind,
    value: &[u8],
    note: &str,
) -> Result<Sealed, VaultError> {
    let nonce =
        atm_sync_protocol::encoding::random_bytes::<NONCE_BYTES>().ok_or(VaultError::Random)?;
    seal_item_with_nonce(lk, item_id, lk_ver, kind, value, note, &nonce)
}

/// 指定 nonce 的加密。只给向量与 [`seal_item`] 用：生产路径每次都必须取新的随机 nonce。
#[doc(hidden)]
pub fn seal_item_with_nonce(
    lk: &Key32,
    item_id: &str,
    lk_ver: u32,
    kind: Kind,
    value: &[u8],
    note: &str,
    nonce: &[u8; NONCE_BYTES],
) -> Result<Sealed, VaultError> {
    let plain = encode_plain(value, note);
    let key = k_local(lk);
    let aead = Aes256Gcm::new_from_slice(key.expose_secret()).map_err(|_| VaultError::Crypto)?;
    let aad = local_aad(item_id, lk_ver, kind);
    let cipher = aead
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plain.expose_secret(),
                aad: &aad,
            },
        )
        .map_err(|_| VaultError::Crypto)?;
    Ok(Sealed {
        nonce: nonce.to_vec(),
        cipher,
    })
}

/// 解密一个条目值。认证失败（钥匙不对、行被改过、AAD 字段被换）是 [`VaultError::Crypto`]。
pub fn open_item(
    lk: &Key32,
    item_id: &str,
    lk_ver: u32,
    kind: Kind,
    sealed: &Sealed,
) -> Result<ItemPlain, VaultError> {
    if sealed.nonce.len() != NONCE_BYTES || sealed.cipher.len() < TAG_BYTES {
        return Err(VaultError::Corrupt);
    }
    let key = k_local(lk);
    let aead = Aes256Gcm::new_from_slice(key.expose_secret()).map_err(|_| VaultError::Crypto)?;
    let aad = local_aad(item_id, lk_ver, kind);
    let plain = aead
        .decrypt(
            Nonce::from_slice(&sealed.nonce),
            Payload {
                msg: &sealed.cipher,
                aad: &aad,
            },
        )
        .map(SecretBytes::new)
        .map_err(|_| VaultError::Crypto)?;
    decode_plain(&plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lk() -> Key32 {
        Key32::from_bytes([7; 32])
    }

    #[test]
    fn notes_are_written_as_jcs_strings() {
        let plain = encode_plain(b"x", "a\"b\\c\n\u{1}é");
        let expected = r#"{"note":"a\"b\\c\n\u0001é","v":1,"value":"eA"}"#;
        assert_eq!(plain.expose_secret(), expected.as_bytes());
        let back = decode_plain(&plain).unwrap();
        assert_eq!(back.note, "a\"b\\c\n\u{1}é");
        assert_eq!(back.value.expose_secret(), b"x");
    }

    #[test]
    fn every_aad_field_is_bound() {
        let sealed = seal_item(&lk(), "ID1", 1, Kind::Env, b"value", "n").unwrap();
        assert_eq!(sealed.nonce.len(), NONCE_BYTES);
        let ok = open_item(&lk(), "ID1", 1, Kind::Env, &sealed).unwrap();
        assert_eq!(ok.value.expose_secret(), b"value");
        assert_eq!(ok.note, "n");
        for (id, ver, kind) in [
            ("ID2", 1, Kind::Env),
            ("ID1", 2, Kind::Env),
            ("ID1", 1, Kind::File),
        ] {
            assert!(matches!(
                open_item(&lk(), id, ver, kind, &sealed),
                Err(VaultError::Crypto)
            ));
        }
        assert!(matches!(
            open_item(&Key32::from_bytes([8; 32]), "ID1", 1, Kind::Env, &sealed),
            Err(VaultError::Crypto)
        ));
        let mut tampered = sealed.clone();
        tampered.cipher[0] ^= 1;
        assert!(open_item(&lk(), "ID1", 1, Kind::Env, &tampered).is_err());
    }

    #[test]
    fn each_seal_takes_a_new_nonce() {
        let a = seal_item(&lk(), "ID1", 1, Kind::Env, b"v", "").unwrap();
        let b = seal_item(&lk(), "ID1", 1, Kind::Env, b"v", "").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.cipher, b.cipher);
    }

    #[test]
    fn malformed_plaintext_is_corrupt() {
        for bad in [
            &br#"{"note":"","v":2,"value":"eA"}"#[..],
            br#"{"note":"","v":1,"value":"eA","x":1}"#,
            br#"{"note":"","v":1}"#,
            br#"{"note":"","v":1,"value":"e"}"#,
            b"not json",
        ] {
            assert!(matches!(
                decode_plain(&SecretBytes::new(bad.to_vec())),
                Err(VaultError::Corrupt)
            ));
        }
    }
}
