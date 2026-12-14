//! 经电脑同步通道上云的条目密文（ATM-D-797 的最小实现；规格 docs/secrets-vault.md 勘误 E-1）。
//!
//! 「库同步钥」VK 由空间密钥派生（`atm_sync_protocol::desk::DeskKeys::vault_sync_key`），同一个空间里的电脑都算得
//! 出同一把，不另做成员封装。条目进入同步时，本机 LK 的密文先在内存里解开，再用 VK 加密成这里的「同步密文」；
//! 接收方用 VK 解开，再用自己的 LK 加密后落库。明文只在 [`SecretBytes`] / [`SecretText`] 里，离开作用域清零。
//!
//! - `K_sync = HKDF-SHA256(VK, salt "atm-vault-sync/v1", info "item")`；
//! - AAD = `lp("vault-sync-item/1", spaceId, 条目 ID, vrev, kind)`：换空间、换条目、换版本、换类型都解不开；
//! - 明文与本机条目相同（§4.4 的 JCS `{note, v, value}`）；AES-256-GCM；
//! - nonce 是确定的：`HKDF-SHA256(K_sync, salt "atm-vault-sync-nonce/1", info = sha256(明文) ‖ AAD)` 的前 12 字节
//!   （明文即上面的 JCS，值与备注都在里面；摘要定长 32 字节，拼接无歧义）。同一个位置、同一份内容总是得到同样的
//!   密文，上传中途断了再传时云端已写的分片不必重写；位置或内容（值、备注）有一处不同，nonce 就不同，同一个 nonce
//!   不会加密两份不同的明文。
//!
//! 外层仍是机器空间的信封 v2（空间密钥加密），所以云端看到的是两层密文。

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::VaultError;
use crate::codec::{Field, lp};
use crate::limits::{ITEM_PLAIN_MAX, NONCE_BYTES, TAG_BYTES};
use crate::local::{ItemPlain, Kind, Sealed, decode_plain, encode_plain};
use crate::secret::{Key32, SecretBytes};

const SYNC_SALT: &str = "atm-vault-sync/v1";
const SYNC_INFO: &str = "item";
const SYNC_AAD_TAG: &str = "vault-sync-item/1";
const NONCE_SALT: &str = "atm-vault-sync-nonce/1";

/// `K_sync(VK)`。
fn k_sync(vk: &Key32) -> Key32 {
    let hk = Hkdf::<Sha256>::new(Some(SYNC_SALT.as_bytes()), vk.expose_secret());
    let mut okm = [0u8; 32];
    hk.expand(SYNC_INFO.as_bytes(), &mut okm)
        .expect("32 bytes is a valid HKDF-SHA256 length");
    let key = Key32::from_bytes(okm);
    zeroize::Zeroize::zeroize(&mut okm);
    key
}

/// 同步密文的 AAD。
pub fn sync_aad(space_id: &str, item_id: &str, vrev: &str, kind: Kind) -> Vec<u8> {
    lp(&[
        Field::Str(SYNC_AAD_TAG),
        Field::Str(space_id),
        Field::Str(item_id),
        Field::Str(vrev),
        Field::Str(kind.as_str()),
    ])
}

/// 一个条目的同步位置：空间、条目、版本、类型（全部进 AAD）。
#[derive(Clone, Copy, Debug)]
pub struct SyncSlot<'a> {
    pub space_id: &'a str,
    pub item_id: &'a str,
    pub vrev: &'a str,
    pub kind: Kind,
}

/// 这个位置、这份明文的 nonce（见模块说明）。
fn nonce_for(key: &Key32, aad: &[u8], plain: &[u8]) -> [u8; NONCE_BYTES] {
    let hk = Hkdf::<Sha256>::new(Some(NONCE_SALT.as_bytes()), key.expose_secret());
    let mut info = Sha256::digest(plain).to_vec();
    info.extend_from_slice(aad);
    let mut nonce = [0u8; NONCE_BYTES];
    hk.expand(&info, &mut nonce)
        .expect("12 bytes is a valid HKDF-SHA256 length");
    nonce
}

/// 用 VK 加密已经解开的条目内容。同一个位置（空间、条目、vrev、类型）、同一份内容总是得到同样的密文。
pub fn seal_sync(vk: &Key32, slot: SyncSlot<'_>, item: &ItemPlain) -> Result<Sealed, VaultError> {
    let plain = encode_plain(item.value.expose_secret(), item.note.expose_secret());
    let key = k_sync(vk);
    let aead = Aes256Gcm::new_from_slice(key.expose_secret()).map_err(|_| VaultError::Crypto)?;
    let aad = sync_aad(slot.space_id, slot.item_id, slot.vrev, slot.kind);
    let nonce = nonce_for(&key, &aad, plain.expose_secret());
    let cipher = aead
        .encrypt(
            Nonce::from_slice(&nonce),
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

/// 用 VK 解开同步密文。认证失败（空间、条目、版本、类型对不上，或被改过）是 [`VaultError::Crypto`]。
pub fn open_sync(vk: &Key32, slot: SyncSlot<'_>, sealed: &Sealed) -> Result<ItemPlain, VaultError> {
    if sealed.nonce.len() != NONCE_BYTES
        || sealed.cipher.len() < TAG_BYTES
        || sealed.cipher.len() > ITEM_PLAIN_MAX + TAG_BYTES
    {
        return Err(VaultError::Corrupt);
    }
    let key = k_sync(vk);
    let aead = Aes256Gcm::new_from_slice(key.expose_secret()).map_err(|_| VaultError::Crypto)?;
    let aad = sync_aad(slot.space_id, slot.item_id, slot.vrev, slot.kind);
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
    use crate::secret::SecretText;

    fn vk() -> Key32 {
        Key32::from_bytes([3; 32])
    }

    fn item() -> ItemPlain {
        ItemPlain {
            value: SecretBytes::new(b"token-value".to_vec()),
            note: SecretText::copy_from("note"),
        }
    }

    fn slot<'a>(space: &'a str, id: &'a str, vrev: &'a str, kind: Kind) -> SyncSlot<'a> {
        SyncSlot {
            space_id: space,
            item_id: id,
            vrev,
            kind,
        }
    }

    #[test]
    fn every_aad_field_and_the_key_are_bound() {
        let at = slot("S1", "ID1", "0000000000010000-0001", Kind::Env);
        let sealed = seal_sync(&vk(), at, &item()).unwrap();
        let back = open_sync(&vk(), at, &sealed).unwrap();
        assert_eq!(back.value.expose_secret(), b"token-value");
        assert_eq!(back.note.expose_secret(), "note");
        assert!(!sealed.cipher.windows(11).any(|w| w == b"token-value"));
        for other in [
            slot("S2", "ID1", "0000000000010000-0001", Kind::Env),
            slot("S1", "ID2", "0000000000010000-0001", Kind::Env),
            slot("S1", "ID1", "0000000000010000-0002", Kind::Env),
            slot("S1", "ID1", "0000000000010000-0001", Kind::File),
        ] {
            assert!(matches!(
                open_sync(&vk(), other, &sealed),
                Err(VaultError::Crypto)
            ));
        }
        assert!(matches!(
            open_sync(&Key32::from_bytes([4; 32]), at, &sealed),
            Err(VaultError::Crypto)
        ));
        // 本机 LK 的格式与这里不通用：同一把钥匙当 LK 用也解不开（盐与 AAD 都不同）。
        assert!(crate::local::open_item(&vk(), "ID1", 1, Kind::Env, &sealed).is_err());
        // 同一个位置得到同样的密文（重传时分片不变）；换一个 vrev，nonce 就不同。
        assert_eq!(seal_sync(&vk(), at, &item()).unwrap(), sealed);
        let next = slot("S1", "ID1", "0000000000010000-0002", Kind::Env);
        assert_ne!(seal_sync(&vk(), next, &item()).unwrap().nonce, sealed.nonce);
    }

    /// nonce 绑定内容（评审 R1-3）：同一个位置换了值或备注，nonce 就不同；同一份内容 nonce 相同。
    #[test]
    fn the_nonce_is_bound_to_the_value_and_the_note() {
        let at = slot("S1", "ID1", "0000000000010000-0001", Kind::Env);
        let base = seal_sync(&vk(), at, &item()).unwrap();
        let other_value = ItemPlain {
            value: SecretBytes::new(b"token-valuf".to_vec()),
            note: SecretText::copy_from("note"),
        };
        let other_note = ItemPlain {
            value: SecretBytes::new(b"token-value".to_vec()),
            note: SecretText::copy_from("notf"),
        };
        let a = seal_sync(&vk(), at, &other_value).unwrap();
        let b = seal_sync(&vk(), at, &other_note).unwrap();
        assert_ne!(a.nonce, base.nonce);
        assert_ne!(b.nonce, base.nonce);
        assert_ne!(a.nonce, b.nonce);
        assert_eq!(seal_sync(&vk(), at, &item()).unwrap().nonce, base.nonce);
        assert_eq!(seal_sync(&vk(), at, &other_note).unwrap(), b);
        for (sealed, plain) in [(&a, &other_value), (&b, &other_note)] {
            let back = open_sync(&vk(), at, sealed).unwrap();
            assert_eq!(back.value.expose_secret(), plain.value.expose_secret());
            assert_eq!(back.note.expose_secret(), plain.note.expose_secret());
        }
    }
}
