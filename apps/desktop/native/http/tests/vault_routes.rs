//! 守卫②（ADR-020 §8「Agent 403」；规格 §8.3；WI-02）：Agent 凭证调每一条密钥库用户路由（含读路由），一律
//! 403 `USER_AUTHORIZATION_REQUIRED`，库与文件无变化。
//!
//! - 路由的枚举按能力目录生成：「User 有、Agent 没有」（[`Capability::is_user_exclusive`]，不分读写）的 `vault.*`
//!   能力，取 §8.3 路由表里用到它的每一条；表里每条路由的能力也必须是这一类（阳性对照：把 `vault.read` 改成
//!   Agent 可读，表的一致性断言先变红）。
//! - 总表（`ROUTES`）里 `/api/v1/vault/` 下的每一条都是拒绝桩，能力与 §8.3 一致；还没接上处理器的用户路由与表外
//!   路径由前缀兜底拒绝。
//! - 动态：库里有条目、有历史、有使用记录时，Agent 带一个不是 JSON 的 body 调每一条（拒绝桩不读 body，否则会是
//!   400），整库与数据目录逐字节不变；阳性对照：同一个服务由 User 改一次，指纹一定变。

mod support;

use atm_domain::capability::Capability;
use atm_domain::principal::Principal;
use atm_http::rest::{Deny, Disp, ROUTES};
use atm_http::vault_routes::{USER_PREFIX, VAULT_AGENT_ROUTES, VAULT_USER_ROUTES};
use atm_service::vault::Vault;
use atm_service::vault::access::Scope;
use atm_service::vault::items::{ItemPatch, NewItem};
use atm_vault::keyfile::Sealer;
use atm_vault::local::Kind;
use atm_vault::secret::SecretBytes;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use support::*;

/// 测试用的「DPAPI」：可逆变换。真实 DPAPI 在 `atm-runtime` 的单元测试里用测试专用 entropy 验。
struct Fake;

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        Some(
            sealed
                .strip_prefix(b"FAKE")?
                .iter()
                .map(|b| b ^ 0x5a)
                .collect(),
        )
    }
}

fn user() -> Principal {
    Principal::trusted_ui(atm_domain::principal::UiSurface::Tray)
}

fn vault_world(name: &str) -> World {
    world_built(name, |svc, dir| {
        svc.with_vault(Vault::open(&dir.join("data").join("vault"), Box::new(Fake)))
    })
}

/// 守卫的枚举：User 有、Agent 没有的 `vault.*` 能力。
fn user_exclusive_vault_caps() -> Vec<Capability> {
    Capability::ALL
        .iter()
        .copied()
        .filter(|c| c.as_str().starts_with("vault.") && c.is_user_exclusive())
        .collect()
}

#[test]
fn the_vault_route_table_is_user_exclusive_and_matches_the_inventory() {
    let caps = user_exclusive_vault_caps();
    // 表里每条用户路由的能力都是「User 有、Agent 没有」，都在 /api/v1/vault/ 下。
    for r in VAULT_USER_ROUTES {
        assert!(
            r.capability.is_user_exclusive(),
            "{} {} uses {}, which an Agent holds",
            r.method,
            r.path,
            r.capability.as_str()
        );
        assert!(r.path.starts_with(USER_PREFIX), "{}", r.path);
    }
    // 反过来：每个这样的 vault 能力都有路由（`vault.sync_configure` 的路由全属第 II 部分，§0.1 E8）。
    for c in &caps {
        let routed = VAULT_USER_ROUTES.iter().any(|r| r.capability == *c);
        assert_eq!(
            routed,
            *c != Capability::VaultSyncConfigure,
            "{}",
            c.as_str()
        );
    }
    // Agent 路由不在用户前缀下，能力 Agent 都有。
    for r in VAULT_AGENT_ROUTES {
        assert!(!r.path.starts_with(USER_PREFIX), "{}", r.path);
        assert!(r.capability.grant().agent, "{}", r.capability.as_str());
    }
    // 总表里前缀下的每一条：拒绝桩，能力与 §8.3 一致。
    let mut in_inventory = 0;
    for r in ROUTES.iter().filter(|r| r.path.starts_with(USER_PREFIX)) {
        let Disp::UStar(Deny::Cap(cap)) = r.disp else {
            panic!("#{} {} {} is {:?}", r.n, r.method, r.path, r.disp);
        };
        let spec = VAULT_USER_ROUTES
            .iter()
            .find(|s| s.method == r.method && s.path == r.path)
            .unwrap_or_else(|| panic!("#{} {} {} is not in §8.3", r.n, r.method, r.path));
        assert_eq!(spec.capability, cap, "#{}", r.n);
        in_inventory += 1;
    }
    assert_eq!(in_inventory, 15, "#123–#132, #135–#138 and #142 are wired");
}

fn concrete(path: &str, id: &str, hid: &str) -> String {
    path.split('/')
        .map(|s| match s {
            ":id" => id.to_owned(),
            ":hid" => hid.to_owned(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn database(w: &World) -> BTreeMap<String, Vec<String>> {
    w.svc
        .store()
        .read(|tx| -> rusqlite::Result<BTreeMap<String, Vec<String>>> {
            let tables: Vec<String> = tx
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = BTreeMap::new();
            for t in tables {
                let mut stmt = tx.prepare(&format!("SELECT * FROM \"{t}\""))?;
                let columns = stmt.column_count();
                let mut rows: Vec<String> = stmt
                    .query_map([], |r| {
                        let mut row = Vec::new();
                        for i in 0..columns {
                            row.push(format!("{:?}", r.get_ref(i)?));
                        }
                        Ok(row.join("|"))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                rows.sort();
                out.insert(t, rows);
            }
            Ok(out)
        })
        .unwrap()
}

fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if !rel.contains("atm.sqlite") {
                    out.insert(rel, std::fs::read(&p).unwrap_or_default());
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

type Print = (BTreeMap<String, Vec<String>>, BTreeMap<String, Vec<u8>>);

fn print(w: &World) -> Print {
    (database(w), files(&w.dir))
}

#[test]
fn an_agent_is_refused_on_every_vault_user_route_without_side_effects() {
    let w = vault_world("vault-agent-403");
    let made = w
        .svc
        .vault_create_item(
            &user(),
            NewItem {
                name: "DEPLOY_TOKEN".into(),
                kind: Kind::Env,
                value: SecretBytes::new(b"tok-agent-403-first".to_vec()),
                note: Default::default(),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap();
    let changed = w
        .svc
        .vault_update_item(
            &user(),
            &made.id,
            ItemPatch {
                version: made.version,
                value: Some(SecretBytes::new(b"tok-agent-403-second".to_vec())),
                ..ItemPatch::default()
            },
        )
        .unwrap();
    let history = w.svc.vault_item_history(&user(), &made.id).unwrap();
    let hid = history[0]["historyId"].as_str().unwrap().to_owned();
    let before = print(&w);
    assert!(before.0["vault_items"].len() == 1 && before.0["vault_audit"].len() == 2);

    // 枚举：按能力目录生成，再加上第 II 部分与表外的路径（前缀兜底）。
    let caps = user_exclusive_vault_caps();
    let mut targets: Vec<(String, String, Option<&'static str>)> = VAULT_USER_ROUTES
        .iter()
        .filter(|r| caps.contains(&r.capability))
        .map(|r| {
            (
                r.method.to_owned(),
                concrete(r.path, &made.id, &hid),
                Some(r.capability.as_str()),
            )
        })
        .collect();
    assert_eq!(targets.len(), VAULT_USER_ROUTES.len());
    for (method, path) in [
        ("POST", format!("/api/v1/vault/items/{}/sync", made.id)),
        ("POST", "/api/v1/vault/sync/enable".to_owned()),
        ("POST", "/api/v1/vault/recovery/create".to_owned()),
        ("GET", "/api/v1/vault/no-such-route".to_owned()),
        ("PUT", "/api/v1/vault/items".to_owned()),
    ] {
        targets.push((method.to_owned(), path, None));
    }
    for (method, path, capability) in &targets {
        // 不是 JSON 的 body：拒绝桩不读，读了就会是 400。
        let (status, text) = http(w.port, method, path, "{not json");
        assert_eq!(status, 403, "{method} {path}: {text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["code"], "USER_AUTHORIZATION_REQUIRED", "{method} {path}");
        let d = &v["details"];
        assert_eq!(d["principal"], "AGENT", "{method} {path}");
        assert!(
            d["where"].as_str().unwrap().starts_with("ATM"),
            "{method} {path}"
        );
        assert_eq!(d["next_step"], atm_domain::capability::USER_NEXT_STEP);
        if let Some(c) = capability {
            assert_eq!(d["capability"], *c, "{method} {path}");
        }
        assert_eq!(v["fix"]["kind"], "ask_user", "{method} {path}");
        assert!(!text.contains("tok-agent-403"), "{method} {path}: {text}");
    }
    let after = print(&w);
    assert!(before.0 == after.0, "the database changed");
    assert!(before.1 == after.1, "files under the data root changed");

    // 阳性对照：同一个服务换成 User 写一次，指纹一定变（不是空转）。
    w.svc
        .vault_update_item(
            &user(),
            &made.id,
            ItemPatch {
                version: changed.version,
                value: Some(SecretBytes::new(b"tok-agent-403-third".to_vec())),
                ..ItemPatch::default()
            },
        )
        .unwrap();
    assert!(
        print(&w).0 != after.0,
        "positive control did not change anything"
    );
    w.svc.vault_rotate_lk(&user()).unwrap();
    assert!(print(&w).1 != after.1, "rotation did not touch the keyring");
}

/// 开工回执（ATM-D-805）：项目没获准取用时与没有密钥库时一样，没有 `secrets`；获准后给名字与命令，不给值。
#[test]
fn begin_names_the_secrets_only_in_an_allowed_project() {
    let w = vault_world("vault-begin-hint");
    let store = |name: &str| {
        w.svc
            .vault_create_item(
                &user(),
                NewItem {
                    name: name.into(),
                    kind: Kind::Env,
                    value: SecretBytes::new(b"tok-begin-hint-value".to_vec()),
                    note: Default::default(),
                    sync: false,
                    group: String::new(),
                },
            )
            .unwrap();
    };
    for name in ["B_TOKEN", "A_TOKEN"] {
        store(name);
    }
    let begin = || {
        call(
            &w,
            "core",
            "atm_begin",
            serde_json::json!({"project": w.project, "cwd": w.dir.to_string_lossy(), "agent_id": "claude-code"}),
        )["structuredContent"]
            .clone()
    };
    let before = begin();
    assert!(before.get("project").is_some(), "{before}");
    assert!(before.get("secrets").is_none(), "{before}");
    w.svc
        .vault_set_project_access(&user(), &w.project, Some(Scope::Keep))
        .unwrap();
    let after = begin();
    assert_eq!(
        after["secrets"]["names"],
        serde_json::json!(["A_TOKEN", "B_TOKEN"]),
        "{after}"
    );
    assert!(
        after["secrets"]["run"]
            .as_str()
            .unwrap()
            .ends_with(&format!(
                " secret run --project {} -e <NAME> -- <command>",
                w.project
            ))
    );
    assert!(
        after["secrets"]["set"]
            .as_str()
            .unwrap()
            .ends_with(&format!(
                " secret set <NAME> --from-file <path> --project {}",
                w.project
            ))
    );
    assert!(!after.to_string().contains("tok-begin-hint"));
    assert!(after["secrets"].get("list").is_none(), "{after}");
    // 放不下就一个都不列，只给总数和列出它们的命令（ATM-T-1346）。
    for n in 0..19 {
        store(&format!("C_TOKEN_{n:02}"));
    }
    let crowded = begin();
    assert_eq!(
        (&crowded["secrets"]["names"], &crowded["secrets"]["more"]),
        (&serde_json::json!([]), &serde_json::json!(21)),
        "{crowded}"
    );
    assert!(
        crowded["secrets"]["list"]
            .as_str()
            .unwrap()
            .ends_with(&format!(" secret list --project {}", w.project))
    );

    // 存密钥（ATM-D-807）的错误不带回值：类型不对、多出来的字段、名字不合格、同名。
    for body in [
        serde_json::json!({"name": "X", "value": ["tok-echoed-value"]}),
        serde_json::json!({"name": "X", "value": "tok-echoed-value", "nope": 1}),
        serde_json::json!({"nmae": "X", "value": "tok-echoed-value"}),
        serde_json::json!({"name": "tok-echoed-value!", "value": "tok-echoed-value"}),
        serde_json::json!({"name": "A_TOKEN", "value": "tok-echoed-value"}),
        serde_json::json!("tok-echoed-value"),
    ] {
        let (status, text) = http(w.port, "POST", "/api/v1/secrets", &body.to_string());
        assert_eq!(status, 400, "{text}");
        assert!(!text.contains("tok-echoed"), "{body} {text}");
        // 没有能照着重发、却缺了真值的调用（评审 r1 R1-3）。
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(v["fix"]["call"].is_null(), "{body} {text}");
    }

    // 回执提示与取用同一套判断（评审 r1 R1-2、R1-3）：在垃圾箱里、库里在用的钥匙不在时都不给。
    let hint = || w.svc.vault_names_for_begin(&w.project);
    let set = |sql: &'static str| {
        w.svc
            .store()
            .write(move |tx| tx.execute_batch(sql))
            .unwrap()
    };
    assert!(hint().is_some());
    set("UPDATE projects SET lifecycle = 'TRASHED'");
    assert!(hint().is_none());
    set("UPDATE projects SET lifecycle = 'ACTIVE'");
    assert!(hint().is_some());
    set("UPDATE vault_local SET lk_active = 99");
    assert!(hint().is_none());
    let (status, text) = http(
        w.port,
        "GET",
        &format!("/api/v1/secrets?project={}", w.project),
        "",
    );
    assert!(text.contains("VAULT_UNAVAILABLE"), "{status} {text}");
}
