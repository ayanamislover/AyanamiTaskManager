//! 机器空间的钥与哈希名（§5.1、§2.9）。
//!
//! 派生与手机协议相同，只换 salt（`atm-desk/v1`）：同一串空间密钥在两种空间里得到不同的钥，手机空间的对象
//! 用机器空间的钥打不开，反之亦然。[`DeskKeys`] 是单独的类型，机器空间的信封只收它，不会误用手机的钥。

use sha2::Sha256;

use crate::Result;
use crate::crypto::{SpaceKeys, decode_space_secret};
use crate::desk::limits::HKDF_SALT;

/// 密钥库的「库同步钥」VK 的 HKDF info（ATM-D-797；密钥库规格勘误 E-1）。
const VAULT_INFO: &[u8] = b"atm/vault-sync/v1";

/// 机器空间的钥。`Debug` 不打印钥本身。
#[derive(Clone)]
pub struct DeskKeys {
    space: SpaceKeys,
    /// 库同步钥 VK：与两把派生钥同一个 HKDF（同一个 salt、同一串空间密钥），换一个 info。
    vault: [u8; 32],
}

impl std::fmt::Debug for DeskKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeskKeys")
            .field("kid", &self.space.kid)
            .finish_non_exhaustive()
    }
}

impl DeskKeys {
    /// 空间密钥（base64url 的 32 字节）→ 两把派生钥、kid 与库同步钥。
    pub fn derive(secret: &str) -> Result<DeskKeys> {
        let space = SpaceKeys::derive_with_salt(secret, HKDF_SALT.as_bytes())?;
        let raw = decode_space_secret(secret)?;
        let hk = hkdf::Hkdf::<Sha256>::new(Some(HKDF_SALT.as_bytes()), &raw);
        let mut vault = [0u8; 32];
        // 32 字节远小于 HKDF-SHA256 的输出上限，不会失败。
        let _ = hk.expand(VAULT_INFO, &mut vault);
        Ok(DeskKeys { space, vault })
    }

    /// 识别配错密钥用的 8 位 hex（`HMAC(names, "kid")` 的前 8 位），不是秘密。
    pub fn kid(&self) -> &str {
        &self.space.kid
    }

    /// 密钥库的库同步钥 VK（`HKDF(空间密钥, salt "atm-desk/v1", info "atm/vault-sync/v1")`）。同一个空间里的电脑
    /// 都算得出同一把；只交给密钥库的服务层加解密条目，调用方不保存、不打印。
    pub fn vault_key(&self) -> [u8; 32] {
        self.vault
    }

    /// 密钥库条目的 `V = HMAC(names, "vault:" + 条目 ID)` 的前 20 位（对象键 `<D>/v/<V>/<vrev>`）。
    pub fn vault_item_hash(&self, item_id: &str) -> String {
        self.prefix(&format!("vault:{item_id}"), 20)
    }

    /// `P = HMAC(names, "project:" + project_id)` 的前 20 位。用项目 ID 而不是代码（§2.9）。
    pub fn project_hash(&self, project_id: &str) -> String {
        self.prefix(&format!("project:{project_id}"), 20)
    }

    /// `C = HMAC(names, "code:" + 项目代码)` 的前 20 位（代码占位 `<D>/code/<C>`）。
    pub fn code_hash(&self, code: &str) -> String {
        self.prefix(&format!("code:{code}"), 20)
    }

    /// `E = HMAC(names, "item:" + project_id + ":" + 任务 id)` 的前 20 位（领取文档 `k/<E>`）。
    pub fn item_hash(&self, project_id: &str, work_item_id: &str) -> String {
        self.prefix(&format!("item:{project_id}:{work_item_id}"), 20)
    }

    fn prefix(&self, message: &str, len: usize) -> String {
        self.space.hmac_hex(message)[..len].to_owned()
    }

    pub(crate) fn inner(&self) -> &SpaceKeys {
        &self.space
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::to_hex;

    /// §10.3：两把派生钥本身（只有 crate 内部看得到）。
    #[test]
    fn derived_keys_match_the_vector() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/vectors/desk/keys.json")).unwrap();
        let k = DeskKeys::derive(v["secret"].as_str().unwrap()).unwrap();
        let (aead, names) = k.inner().raw_keys();
        assert_eq!(to_hex(aead), v["aead"].as_str().unwrap());
        assert_eq!(to_hex(names), v["names"].as_str().unwrap());
        assert!(!format!("{k:?}").contains(&to_hex(aead)));
    }

    /// 库同步钥（ATM-D-797）：同一串空间密钥得到同一把；换一串就不同；与两把派生钥都不同；`Debug` 不打印它。
    #[test]
    fn the_vault_key_is_derived_and_never_printed() {
        let secret = crate::encoding::to_base64url(&[7u8; 32]);
        let other = crate::encoding::to_base64url(&[8u8; 32]);
        let k = DeskKeys::derive(&secret).unwrap();
        assert_eq!(
            k.vault_key(),
            DeskKeys::derive(&secret).unwrap().vault_key()
        );
        assert_ne!(k.vault_key(), DeskKeys::derive(&other).unwrap().vault_key());
        let (aead, names) = k.inner().raw_keys();
        assert_ne!(&k.vault_key(), aead);
        assert_ne!(&k.vault_key(), names);
        let printed = format!("{k:?}");
        assert!(!printed.contains(&to_hex(&k.vault_key())), "{printed}");
        assert!(
            !printed.contains(&format!("{:?}", k.vault_key())),
            "{printed}"
        );
        assert_eq!(k.vault_item_hash("A").len(), 20);
        assert_ne!(k.vault_item_hash("A"), k.vault_item_hash("B"));
    }
}
