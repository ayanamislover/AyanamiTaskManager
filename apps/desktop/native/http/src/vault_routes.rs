//! 加密密钥库的 REST 路由表（规格 docs/secrets-vault.md §8.3；ADR-020 §7.4；WI-02）。
//!
//! - **用户路由**（`/api/v1/vault/*`）：只经 ui-bridge 的 User。Agent HTTP 上每一条都是不读 body、不碰服务的
//!   拒绝桩（403 `USER_AUTHORIZATION_REQUIRED`，与 06 的 U\* 同一个信封）：已接上处理器的在总表
//!   （`crate::rest::ROUTES` #123～#132、#135～#138、#142），其余（还没接上的、第 II 部分的、表外的、方法不对的）由 [`denial_for`]
//!   一并拒绝——以后加的路由忘了登记，Agent 也碰不到。
//! - **Agent 路由**（`/api/v1/projects/:code/secret-*`）：Agent 与 User 都有的能力。处理器随 MCP `atm_secret`
//!   在 WI-05 接上（06 的 A 路由与工具共用参数与回执）；在那之前 Agent HTTP 上是 404。
//! - 只登记第 I 部分的路由；标「II」的名字保留不用、不注册（§0.1 E8）。
//!
//! 守卫②（`tests/vault_routes.rs`）：路由的能力按「User 有、Agent 没有」枚举，Agent 凭证调每一条用户路由
//! 都是 403 且库与文件不变；阳性对照把 `vault.read` 改成 Agent 可读，守卫必须变红。

use atm_domain::capability::{Capability as C, USER_NEXT_STEP};
use atm_domain::error::{Committed, DomainError, Envelope, ErrorCode, Fix};

/// 一条密钥库路由。路径用 2.0 的 `:参数` 写法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultRoute {
    pub method: &'static str,
    pub path: &'static str,
    pub capability: C,
}

const fn r(method: &'static str, path: &'static str, capability: C) -> VaultRoute {
    VaultRoute {
        method,
        path,
        capability,
    }
}

/// 用户路由的前缀（Agent HTTP 上的兜底拒绝也按它）。
pub const USER_PREFIX: &str = "/api/v1/vault/";

/// §8.3 的用户路由（第 I 部分）。
pub const VAULT_USER_ROUTES: &[VaultRoute] = &[
    r("GET", "/api/v1/vault/status", C::VaultRead),
    r("GET", "/api/v1/vault/items", C::VaultRead),
    r("POST", "/api/v1/vault/items", C::VaultWrite),
    r("PATCH", "/api/v1/vault/items/:id", C::VaultWrite),
    r("DELETE", "/api/v1/vault/items/:id", C::VaultWrite),
    r("GET", "/api/v1/vault/items/:id/history", C::VaultRead),
    r("GET", "/api/v1/vault/history", C::VaultRead),
    r(
        "POST",
        "/api/v1/vault/items/:id/history/:hid/restore",
        C::VaultWrite,
    ),
    r("POST", "/api/v1/vault/items/:id/reveal", C::VaultReveal),
    r("POST", "/api/v1/vault/items/:id/copy", C::VaultReveal),
    r("POST", "/api/v1/vault/items/:id/save-file", C::VaultReveal),
    r("POST", "/api/v1/vault/items/export-env", C::VaultReveal),
    r(
        "POST",
        "/api/v1/vault/items/import-env/preview",
        C::VaultWrite,
    ),
    r(
        "POST",
        "/api/v1/vault/items/import-env/commit",
        C::VaultWrite,
    ),
    r("GET", "/api/v1/vault/grants", C::VaultRead),
    r("GET", "/api/v1/vault/requests", C::VaultRead),
    r("POST", "/api/v1/vault/grants", C::VaultGrant),
    r("PATCH", "/api/v1/vault/grants/:id", C::VaultGrant),
    r("POST", "/api/v1/vault/grants/:id/revoke", C::VaultGrant),
    r("POST", "/api/v1/vault/requests/:id/approve", C::VaultGrant),
    r("POST", "/api/v1/vault/requests/:id/reject", C::VaultGrant),
    r("POST", "/api/v1/vault/runs/:id/confirm", C::VaultGrant),
    r("GET", "/api/v1/vault/audit", C::VaultRead),
    r("POST", "/api/v1/vault/lk/rotate", C::VaultWrite),
    // 按项目授权（ATM-D-805，§13）。
    r("GET", "/api/v1/vault/access", C::VaultRead),
    r("PUT", "/api/v1/vault/access/:code", C::VaultGrant),
    // 分组（ATM-D-810）。
    r("PUT", "/api/v1/vault/groups", C::VaultWrite),
];

/// §8.3 的 Agent 路由（Agent 与 User 都有；`secret-requests` 只有 Agent）。
pub const VAULT_AGENT_ROUTES: &[VaultRoute] = &[
    r(
        "GET",
        "/api/v1/projects/:code/secret-commands",
        C::VaultCommandsRead,
    ),
    r("POST", "/api/v1/projects/:code/secret-runs", C::VaultRun),
    r("GET", "/api/v1/projects/:code/secret-runs/:id", C::VaultRun),
    r(
        "POST",
        "/api/v1/projects/:code/secret-runs/:id/cancel",
        C::VaultRun,
    ),
    r(
        "POST",
        "/api/v1/projects/:code/secret-requests",
        C::VaultRequest,
    ),
];

/// 按 §8.3 的写法匹配一条用户路由（`:参数` 段匹配任意一段）。
pub fn find_user_route(method: &str, path: &str) -> Option<&'static VaultRoute> {
    let segments: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    VAULT_USER_ROUTES.iter().find(|r| {
        let pattern: Vec<&str> = r.path.split('/').collect();
        r.method.eq_ignore_ascii_case(method)
            && pattern.len() == segments.len()
            && pattern
                .iter()
                .zip(&segments)
                .all(|(p, s)| p.starts_with(':') || p == s)
    })
}

/// 用户入口（拒绝信封的 `where`）：表里的路由取能力的入口，表外的路径取密钥库页。
const VAULT_ENTRY: &str = "ATM 窗口 → 工作区 → 密钥库";

/// Agent HTTP 上 `/api/v1/vault/` 下任何方法、任何路径的拒绝：不读 body、不碰服务。总表里登记了的（#123～#132、#135～#138、#142）
/// 与 U\* 拒绝桩是同一个信封（[`crate::rest::denial`]，带 `route`）；其余按 §8.3 的表或前缀兜底
/// （[`fallback_denial`]）。
pub fn denial_for(method: &str, path: &str) -> Envelope {
    if let Some(spec) = find_user_route(method, path)
        && let Some(route) = crate::rest::ROUTES
            .iter()
            .find(|r| r.method == spec.method && r.path == spec.path)
    {
        return crate::rest::denial(route, crate::rest::Deny::Cap(spec.capability));
    }
    fallback_denial(method, path)
}

/// 前缀兜底：同 U\* 拒绝桩的信封，没有 `route`。说明里只写表里的路由写法或前缀，不回显请求路径。
pub fn fallback_denial(method: &str, path: &str) -> Envelope {
    let route = find_user_route(method, path);
    let entry = route
        .and_then(|r| r.capability.user_entry())
        .unwrap_or(VAULT_ENTRY);
    let shown = route.map_or("/api/v1/vault/*", |r| r.path);
    let method = route.map_or("", |r| r.method);
    let mut e = DomainError::new(
        ErrorCode::USER_AUTHORIZATION_REQUIRED,
        format!("{method} {shown} 只能由用户在 ATM 桌面端操作（{entry}）")
            .trim_start()
            .to_owned(),
    )
    .detail("principal", "AGENT")
    .detail("where", entry)
    .detail("next_step", USER_NEXT_STEP);
    if let Some(r) = route {
        e = e.detail("capability", r.capability.as_str());
    }
    Envelope::new(
        e,
        Committed::No,
        None,
        Fix::AskUser {
            message: format!("请用户在 {entry} 完成这一步"),
        },
    )
}
