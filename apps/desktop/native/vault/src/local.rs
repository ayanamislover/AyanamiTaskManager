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
use serde_json::Value;
use sha2::Sha256;

use crate::VaultError;
use crate::codec::{Field, lp};
use crate::json;
use crate::limits::{FILE_MAX, ITEM_PLAIN_MAX, NONCE_BYTES, TAG_BYTES, VAULT_FORMAT, b64url_len};
use crate::plain::{b64url_decode_secret, b64url_write, jcs_string, sized};
use crate::secret::{Key32, SecretBytes, SecretText};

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

/// 解密后的条目内容：值与备注（备注也只在密文里，ADR-020 §2.2，同样清零）。
#[derive(Debug)]
pub struct ItemPlain {
    pub value: SecretBytes,
    pub note: SecretText,
}

/// 一份密封值（§4.2），拆成库里的两列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub nonce: Vec<u8>,
    /// `ciphertext ‖ tag`。
    pub cipher: Vec<u8>,
}

/// 明文 JSON（§4.4）。键按 JCS 排序：`note` < `v` < `value`。手写，并且两遍写进大小正好的缓冲区
/// （[`crate::plain::sized`]）：明文不经中间 `String`，也不因扩容留下没清零的旧分配。
pub fn encode_plain(value: &[u8], note: &str) -> SecretBytes {
    let head = format!(",\"v\":{VAULT_FORMAT},\"value\":\"");
    sized(|out| {
        out.put(b"{\"note\":");
        jcs_string(out, note);
        out.put(head.as_bytes());
        b64url_write(out, value);
        out.put(b"\"}");
    })
}

/// 条目明文的解析预算（评审 r3 P2-02）：一层对象、三个字段；值的 base64 文本最长 `FILE_MAX` 的编码长度。
const ITEM_JSON: json::Limits = json::Limits {
    input: ITEM_PLAIN_MAX,
    depth: 2,
    string: b64url_len(FILE_MAX),
    number: 16,
    nodes: 4,
};

/// 解析明文 JSON；字段不全、多字段、重复字段、`v` 不认识、值不是 base64url、超出预算都是损坏。
///
/// 走会清零的 [`json::parse_strict`]（评审 r2 P1-03）：备注带转义也不经 serde_json 的临时缓冲；解析到一半失败、
/// 或字段检查不通过时，已经解出的字符串随 [`json::Doc`] 抹掉。备注那一份直接移交给 [`SecretText`]（不复制），
/// 值从 base64url 直接解码进 [`SecretBytes`]。
pub fn decode_plain(plain: &SecretBytes) -> Result<ItemPlain, VaultError> {
    let mut doc =
        json::parse_strict(plain.expose_secret(), &ITEM_JSON).map_err(|_| VaultError::Corrupt)?;
    let Value::Object(map) = &mut *doc else {
        return Err(VaultError::Corrupt);
    };
    if map.len() != 3 || map.get("v").and_then(Value::as_u64) != Some(u64::from(VAULT_FORMAT)) {
        return Err(VaultError::Corrupt);
    }
    let value = match map.get("value") {
        Some(Value::String(text)) => b64url_decode_secret(text).ok_or(VaultError::Corrupt)?,
        _ => return Err(VaultError::Corrupt),
    };
    let note = match map.get_mut("note") {
        Some(Value::String(text)) => SecretText::new(std::mem::take(text)),
        _ => return Err(VaultError::Corrupt),
    };
    Ok(ItemPlain { value, note })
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
    // 密文的长度上限按明文上限算：超过的不解密，当作损坏（评审 r3 P2-02）。
    if sealed.nonce.len() != NONCE_BYTES
        || sealed.cipher.len() < TAG_BYTES
        || sealed.cipher.len() > ITEM_PLAIN_MAX + TAG_BYTES
    {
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
        // 一次分配、大小正好：写的过程中没有扩容（扩容会留下没清零的旧分配）。
        assert_eq!(plain.capacity(), plain.len());
        let back = decode_plain(&plain).unwrap();
        assert_eq!(back.value.capacity(), back.value.len());
        assert!(!format!("{back:?}").contains("a\"b"), "{back:?}");
        assert_eq!(back.note.expose_secret(), "a\"b\\c\n\u{1}é");
        assert_eq!(back.value.expose_secret(), b"x");
    }

    #[test]
    fn every_aad_field_is_bound() {
        let sealed = seal_item(&lk(), "ID1", 1, Kind::Env, b"value", "n").unwrap();
        assert_eq!(sealed.nonce.len(), NONCE_BYTES);
        let ok = open_item(&lk(), "ID1", 1, Kind::Env, &sealed).unwrap();
        assert_eq!(ok.value.expose_secret(), b"value");
        assert_eq!(ok.note.expose_secret(), "n");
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
            br#"{"note":"","note":"","v":1}"#,
            br#"{"note":1,"v":1,"value":"eA"}"#,
            b"not json",
        ] {
            assert!(matches!(
                decode_plain(&SecretBytes::new(bad.to_vec())),
                Err(VaultError::Corrupt)
            ));
        }
    }

    /// 评审 r2 P1-03：解析成功后的备注直接移交（不复制）；字段检查不通过、JSON 语法错误时，解出的备注与值的
    /// base64 文本在释放前被写成全零（观察那块内存本身）。
    #[test]
    fn decoding_scrubs_what_it_decoded_on_every_path() {
        // JSON 里的 `\n` 转义（解码后是一个换行）。
        const NOTE: &str = r"NOTE-SENTINEL\n-with-escape-0123";
        const VALUE: &str = "VkFMVUUtU0VOVElORUwtMDEyMzQ1Njc4OQ";
        let decoded_note = NOTE.replace("\\n", "\n").len();
        for (name, text) in [
            (
                "version",
                format!(r#"{{"note":"{NOTE}","v":2,"value":"{VALUE}"}}"#),
            ),
            (
                "extra",
                format!(r#"{{"note":"{NOTE}","v":1,"value":"{VALUE}","x":"y"}}"#),
            ),
            (
                "syntax",
                format!(r#"{{"note":"{NOTE}","v":1,"value":"{VALUE}","#),
            ),
        ] {
            crate::plain::observe::start();
            assert!(decode_plain(&SecretBytes::new(text.into_bytes())).is_err());
            let seen = crate::plain::observe::finish();
            let sizes: Vec<usize> = seen.iter().map(Vec::len).collect();
            assert!(
                sizes.contains(&decoded_note) && sizes.contains(&VALUE.len()),
                "{name}: {sizes:?}"
            );
            assert!(seen.iter().all(|b| b.iter().all(|&x| x == 0)), "{name}");
        }
        crate::plain::observe::start();
        let ok = decode_plain(&encode_plain(b"value", "a\nnote")).unwrap();
        let seen = crate::plain::observe::finish();
        // 成功时备注移交出去（容量正好），只有值的 base64 文本被抹掉。
        let sizes: Vec<usize> = seen.iter().map(Vec::len).filter(|&n| n > 0).collect();
        assert_eq!(sizes, vec![7]);
        assert!(seen.iter().all(|b| b.iter().all(|&x| x == 0)));
        assert_eq!(ok.note.expose_secret(), "a\nnote");
    }

    /// 评审 r3 P2-02：最大的合法条目（`FILE_MAX` 字节、最长且全部转义的备注）的明文正好在 `ITEM_PLAIN_MAX` 之内，
    /// 加密后打得开；密文超过上限的不解密，直接当作损坏。
    #[test]
    fn item_plaintext_has_a_size_budget_that_fits_the_largest_item() {
        use crate::limits::{FILE_MAX, ITEM_PLAIN_MAX, NOTE_MAX};
        let value = vec![0xa5u8; FILE_MAX];
        let note = "\u{1}".repeat(NOTE_MAX);
        let plain = encode_plain(&value, &note);
        assert!(
            plain.len() <= ITEM_PLAIN_MAX,
            "{} > {ITEM_PLAIN_MAX}",
            plain.len()
        );
        let sealed = seal_item(&lk(), "ID1", 1, Kind::File, &value, &note).unwrap();
        let opened = open_item(&lk(), "ID1", 1, Kind::File, &sealed).unwrap();
        assert_eq!(opened.value.len(), FILE_MAX);
        let mut big = sealed.clone();
        big.cipher = vec![0; ITEM_PLAIN_MAX + TAG_BYTES + 1];
        assert!(matches!(
            open_item(&lk(), "ID1", 1, Kind::File, &big),
            Err(VaultError::Corrupt)
        ));
        // 明文本身是合法 JSON、但超过预算：不解析，当作损坏。
        let head = r#"{"note":""#;
        let tail = r#"","v":1,"value":"eA"}"#;
        let pad = ITEM_PLAIN_MAX + 1 - head.len() - tail.len();
        let over = SecretBytes::new(format!("{head}{}{tail}", "n".repeat(pad)).into_bytes());
        assert_eq!(over.len(), ITEM_PLAIN_MAX + 1);
        assert!(matches!(decode_plain(&over), Err(VaultError::Corrupt)));
    }
}
