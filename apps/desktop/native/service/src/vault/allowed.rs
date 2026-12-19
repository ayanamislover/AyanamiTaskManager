//! 允许字段（规格 §6.14，ADR-020 §3.8；WI-02 守卫⑤）：密钥库服务产生的错误 `details`、回执、日志行、使用记录，
//! 只能含 ID（ULID）、条目名、授权名、状态与原因的枚举值、计数与字节数、错误码、时间。
//!
//! 实现上全部经过这里：
//! - [`Allowed`] 只能由校验过形状的构造函数造出来，不接受任意字符串（不合形状的输入造不出值）；
//! - 密钥库的错误只由 [`error`] 构造：说明是 `&'static str`（拼不进输入），`details` 只收 [`Allowed`]，原因是
//!   `&'static str`。密钥库模块里别处不写 `DomainError::new` 与 `.detail(`（`tests/vault_allowed.rs` 的静态守卫）。

use atm_domain::error::{DomainError, ErrorCode};
use serde_json::Value;

/// 一个允许的值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed(Value);

const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// 26 位 Crockford ULID（库里各种 ID 的生成器 `atm_store::events::ulid`）。
pub fn is_ulid(text: &str) -> bool {
    text.len() == 26 && text.bytes().all(|b| CROCKFORD.contains(&b))
}

impl Allowed {
    pub fn id(text: &str) -> Option<Self> {
        is_ulid(text).then(|| Self(Value::String(text.to_owned())))
    }

    /// 条目名（§1 `NAME_MAX`、`[A-Za-z0-9_.-]`）。
    pub fn item_name(text: &str) -> Option<Self> {
        super::items::valid_name(text).then(|| Self(Value::String(text.to_owned())))
    }

    /// 授权命令名（§1 `GRANT_NAME`：1～`GRANT_NAME_MAX` 个字符，`[a-z0-9][a-z0-9_-]*`）。
    pub fn grant_name(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= atm_vault::limits::GRANT_NAME_MAX
            && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
        ok.then(|| Self(Value::String(text.to_owned())))
    }

    /// 项目代码（大写字母、数字与 `-_~`）。
    pub fn project_code(text: &str) -> Option<Self> {
        let ok = (1..=64).contains(&text.len())
            && text
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || b"-_~".contains(&c));
        ok.then(|| Self(Value::String(text.to_owned())))
    }

    /// 状态、原因、字段名这类枚举值：只能是编译期常量。
    pub fn word(text: &'static str) -> Self {
        Self(Value::String(text.to_owned()))
    }

    /// 计数与字节数。
    pub fn count(n: i64) -> Self {
        Self(Value::from(n))
    }

    pub fn code(code: ErrorCode) -> Self {
        Self(Value::String(code.as_str().to_owned()))
    }

    pub fn list(items: Vec<Allowed>) -> Self {
        Self(Value::Array(items.into_iter().map(|a| a.0).collect()))
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

/// 密钥库的错误：说明与原因是常量，`details` 只有允许字段。
pub fn error(
    code: ErrorCode,
    message: &'static str,
    reason: Option<&'static str>,
    details: Vec<(&'static str, Allowed)>,
) -> DomainError {
    let mut e = DomainError::new(code, message);
    if let Some(r) = reason {
        e = e.reason(r);
    }
    for (k, v) in details {
        e = e.detail(k, v.0);
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_values_are_allowed() {
        assert!(Allowed::id("01JFZ8M2Q4G7R5T6Y8V9W0X1V1").is_some());
        assert!(Allowed::id("01JFZ8M2Q4G7R5T6Y8V9W0X1VU").is_none());
        assert!(Allowed::id("tok_secret").is_none());
        assert!(Allowed::item_name("DEPLOY_TOKEN").is_some());
        assert!(Allowed::item_name("has space=secret").is_none());
        assert!(Allowed::grant_name("deploy-prod").is_some());
        assert!(Allowed::grant_name("Deploy").is_none());
        assert!(Allowed::grant_name("").is_none());
        assert!(Allowed::project_code("ATM").is_some());
        assert!(Allowed::project_code("tok secret").is_none());
    }
}
