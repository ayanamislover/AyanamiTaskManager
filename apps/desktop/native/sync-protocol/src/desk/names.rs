//! 机器空间的钥与哈希名（§5.1、§2.9）。
//!
//! 派生与手机协议相同，只换 salt（`atm-desk/v1`）：同一串空间密钥在两种空间里得到不同的钥，手机空间的对象
//! 用机器空间的钥打不开，反之亦然。[`DeskKeys`] 是单独的类型，机器空间的信封只收它，不会误用手机的钥。

use crate::Result;
use crate::crypto::SpaceKeys;
use crate::desk::limits::HKDF_SALT;

/// 机器空间的钥。`Debug` 不打印钥本身。
#[derive(Clone, Debug)]
pub struct DeskKeys(SpaceKeys);

impl DeskKeys {
    /// 空间密钥（base64url 的 32 字节）→ 两把派生钥与 kid。
    pub fn derive(secret: &str) -> Result<DeskKeys> {
        SpaceKeys::derive_with_salt(secret, HKDF_SALT.as_bytes()).map(DeskKeys)
    }

    /// 识别配错密钥用的 8 位 hex（`HMAC(names, "kid")` 的前 8 位），不是秘密。
    pub fn kid(&self) -> &str {
        &self.0.kid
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
        self.0.hmac_hex(message)[..len].to_owned()
    }

    pub(crate) fn inner(&self) -> &SpaceKeys {
        &self.0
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
}
