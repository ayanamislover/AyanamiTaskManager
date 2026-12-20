//! 系统任务 `vault.cleanup`（规格 §6.13；评审 r1 P1-04）：历史按时间与总量清理、只删 `pinned = 0`、同一事务调用 E5；
//! 申请过期与删除；运行行删除；使用记录按时间与条数清理；密钥库不可用时整轮跳过；只有这个 System job 能跑。

mod support;

use atm_domain::capability::Capability;
use atm_domain::error::{DomainError, ErrorCode};
use atm_domain::principal::{JobId, Principal};
use atm_domain::time::Timestamp;
use atm_service::vault::Vault;
use atm_service::vault::cleanup::CleanupReport;
use atm_service::vault::hooks::SyncHooks;
use atm_service::vault::items::NewItem;
use atm_vault::keyfile::Sealer;
use atm_vault::limits::{AUDIT_KEEP_ROWS, HISTORY_BYTES_MAX};
use atm_vault::local::Kind;
use atm_vault::secret::{SecretBytes, SecretText};
use rusqlite::Transaction;
use std::sync::{Arc, Mutex};
use support::*;

#[derive(Clone, Default)]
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

/// 记下 E5 的调用，以及调用时这些行是否已经不在（同一事务、删之后）。`phase_b` 为真：用例要放 `pinned = 1` 的行，
/// 阶段 A 的 E7 断言不允许它们出现。
#[derive(Default)]
struct E5 {
    calls: Mutex<Vec<(Vec<String>, i64)>>,
}

impl SyncHooks for E5 {
    fn sync_on_history_delete(
        &self,
        tx: &Transaction<'_>,
        ids: &[String],
    ) -> Result<(), DomainError> {
        let mut left = 0;
        for id in ids {
            left += tx
                .query_row(
                    "SELECT count(*) FROM vault_item_history WHERE id = ?1",
                    [id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap();
        }
        self.calls.lock().unwrap().push((ids.to_vec(), left));
        Ok(())
    }
    fn phase_b(&self) -> bool {
        true
    }
}

fn job() -> Principal {
    Principal::system_job(JobId::VaultCleanup)
}

/// 「现在」：2026-12-11。
const NOW: i64 = 1_796_947_200_000;
const DAY: i64 = 86_400_000;

fn ago(days: i64) -> String {
    Timestamp(NOW - days * DAY).to_string()
}

fn world_with_hooks(name: &str, hooks: Arc<E5>) -> World {
    world_built(name, None, None, move |svc, dir| {
        svc.with_vault(Vault::open_with_hooks(
            &dir.join("vault"),
            Box::new(Fake),
            hooks,
        ))
    })
}

fn sql(w: &World, text: &str) {
    let text = text.to_owned();
    w.svc
        .store()
        .write(move |tx| tx.execute_batch(&text))
        .unwrap();
}

fn count(w: &World, text: &str) -> i64 {
    let text = text.to_owned();
    w.svc
        .store()
        .read(move |tx| tx.query_row(&text, [], |r| r.get(0)))
        .unwrap()
}

fn item(w: &World, name: &str) -> String {
    w.svc
        .vault_create_item(
            &user(),
            NewItem {
                name: name.into(),
                kind: Kind::Env,
                value: SecretBytes::new(b"v".to_vec()),
                note: SecretText::default(),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap()
        .id
}

/// 历史行（密文照抄条目那一行，`lk_ver` 与在用的一致，I6 成立）。
fn history(w: &World, id: &str, item_id: &str, created: &str, bytes: i64, pinned: i64) {
    sql(
        w,
        &format!(
            "INSERT INTO vault_item_history (id, item_id, name, kind, vrev, reason, source_site, lk_ver, nonce, cipher,
                                             bytes, pinned, created_at, expires_at)
             SELECT '{id}', id, name, kind, NULL, 'OVERWRITTEN', NULL, lk_ver, nonce, cipher, {bytes}, {pinned},
                    '{created}', '{created}'
             FROM vault_items WHERE id = '{item_id}'"
        ),
    );
}

#[test]
fn history_is_kept_30_days_and_under_the_byte_cap_and_e5_runs_in_the_same_transaction() {
    let hooks = Arc::new(E5::default());
    let w = world_with_hooks("vault-cleanup-history", hooks.clone());
    let a = item(&w, "A");
    history(&w, "H_OLD", &a, &ago(31), 10, 0);
    history(&w, "H_PINNED_OLD", &a, &ago(400), 10, 1);
    history(&w, "H_NEW", &a, &ago(29), 10, 0);
    let report = w.svc.vault_cleanup(&job(), Timestamp(NOW)).unwrap();
    assert_eq!(report.history_deleted, 1);
    assert_eq!(
        count(
            &w,
            "SELECT count(*) FROM vault_item_history WHERE id IN ('H_PINNED_OLD','H_NEW')"
        ),
        2
    );
    assert_eq!(count(&w, "SELECT count(*) FROM vault_item_history"), 2);
    let calls = hooks.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![(vec!["H_OLD".to_owned()], 0)],
        "E5 after the delete, same transaction"
    );

    // 总量：未钉住的超过 HISTORY_BYTES_MAX 时从旧到新删到不超过；钉住的不算、不删，超限时报告。
    let half = (HISTORY_BYTES_MAX / 2) as i64;
    history(&w, "B1", &a, &ago(5), half, 0);
    history(&w, "B2", &a, &ago(4), half, 0);
    history(&w, "B3", &a, &ago(3), half, 0);
    history(&w, "P_BIG", &a, &ago(2), HISTORY_BYTES_MAX as i64 + 1, 1);
    let report = w.svc.vault_cleanup(&job(), Timestamp(NOW)).unwrap();
    assert_eq!(report.history_deleted, 2, "{report:?}");
    assert!(report.pinned_over);
    assert_eq!(
        count(
            &w,
            "SELECT count(*) FROM vault_item_history WHERE id IN ('B2','B3','H_PINNED_OLD','P_BIG')"
        ),
        4
    );
    assert_eq!(count(&w, "SELECT count(*) FROM vault_item_history"), 4);
    let calls = hooks.calls.lock().unwrap().clone();
    // 从旧到新：29 天前的 H_NEW 比 B1 更旧，先删它；删到 B1 时总量正好等于上限，停。
    assert_eq!(calls[1], (vec!["H_NEW".to_owned(), "B1".to_owned()], 0));
    // 没有可删的：不调 E5。
    w.svc.vault_cleanup(&job(), Timestamp(NOW)).unwrap();
    assert_eq!(hooks.calls.lock().unwrap().len(), 2);
}

#[test]
fn requests_runs_and_the_audit_log_are_trimmed() {
    let w = world_with_hooks("vault-cleanup-rows", Arc::new(E5::default()));
    let a = item(&w, "A");
    let n = |s: &str| format!("'{s}'");
    sql(
        &w,
        &format!(
            "INSERT INTO vault_requests (id, project_id, name, argv_json, cwd_rel, secrets_json, reason, state, created_at,
                                         decided_at, expires_at) VALUES
               ('R_DUE', 'PA', 'x', '[]', '.', '[]', 'r', 'PENDING', {c8}, NULL, {e1}),
               ('R_WAIT', 'PA', 'x', '[]', '.', '[]', 'r', 'PENDING', {c1}, NULL, {f6}),
               ('R_OLD', 'PA', 'x', '[]', '.', '[]', 'r', 'REJECTED', {c40}, {c31}, {c33}),
               ('R_RECENT', 'PA', 'x', '[]', '.', '[]', 'r', 'APPROVED', {c40}, {c29}, {c33});
             INSERT INTO vault_runs (id, grant_id, grant_digest, project_id, state, dir_state, created_at, ended_at) VALUES
               ('U_OLD', 'G', 'd', 'PA', 'EXITED', 'NONE', {c40}, {c31}),
               ('U_REMOVED', 'G', 'd', 'PA', 'FAILED', 'REMOVED', {c40}, {c31}),
               ('U_RECENT', 'G', 'd', 'PA', 'EXITED', 'NONE', {c40}, {c29}),
               ('U_STUCK', 'G', 'd', 'PA', 'EXITED', 'REMOVE_FAILED', {c40}, {c31}),
               ('U_RUNNING', 'G', 'd', 'PA', 'RUNNING', 'PRESENT', {c40}, NULL),
               ('U_PURGED', 'G', 'd', 'GONE', 'EXITED', 'REMOVED', {c1}, {c1});",
            c1 = n(&ago(1)),
            c8 = n(&ago(8)),
            c29 = n(&ago(29)),
            c31 = n(&ago(31)),
            c33 = n(&ago(33)),
            c40 = n(&ago(40)),
            e1 = n(&ago(1)),
            f6 = n(&ago(-6)),
        ),
    );
    // 使用记录：两条超过一年；再补满到上限之外 5 条。
    sql(
        &w,
        &format!(
            "INSERT INTO vault_audit (id, at, principal, action, item_ids_json, result) VALUES
               ('Z_OLD1', '{o}', 'USER', 'ITEM_REVEAL', '[]', 'OK'), ('Z_OLD2', '{o}', 'USER', 'ITEM_REVEAL', '[]', 'OK');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {extra})
             INSERT INTO vault_audit (id, at, principal, action, item_ids_json, result)
               SELECT printf('Y%08d', i), '{r}', 'USER', 'ITEM_REVEAL', '[]', 'OK' FROM n;",
            o = ago(366),
            r = ago(1),
            extra = AUDIT_KEEP_ROWS + 5,
        ),
    );
    let before = count(&w, "SELECT count(*) FROM vault_audit");
    let report = w.svc.vault_cleanup(&job(), Timestamp(NOW)).unwrap();
    assert_eq!(
        (
            report.requests_expired,
            report.requests_deleted,
            report.runs_deleted
        ),
        (1, 1, 3),
        "{report:?}"
    );
    let states = |id: &str| {
        let id = id.to_owned();
        w.svc
            .store()
            .read(move |tx| {
                tx.query_row(
                    "SELECT state FROM vault_requests WHERE id = ?1",
                    [&id],
                    |r| r.get::<_, String>(0),
                )
            })
            .ok()
    };
    assert_eq!(states("R_DUE").as_deref(), Some("EXPIRED"));
    assert_eq!(states("R_WAIT").as_deref(), Some("PENDING"));
    assert_eq!(states("R_OLD"), None);
    assert_eq!(states("R_RECENT").as_deref(), Some("APPROVED"));
    assert_eq!(
        count(
            &w,
            "SELECT count(*) FROM vault_runs WHERE id IN ('U_RECENT','U_STUCK','U_RUNNING')"
        ),
        3
    );
    assert_eq!(count(&w, "SELECT count(*) FROM vault_runs"), 3);
    // 先按时间删两条，再按条数删到上限。最旧的（写入顺序）先删；条目自己的记录（最早写的）也在其中。
    assert_eq!(
        count(&w, "SELECT count(*) FROM vault_audit"),
        AUDIT_KEEP_ROWS as i64
    );
    assert_eq!(report.audit_deleted as i64, before - AUDIT_KEEP_ROWS as i64);
    assert_eq!(
        count(
            &w,
            "SELECT count(*) FROM vault_audit WHERE id LIKE 'Z_OLD%'"
        ),
        0
    );
    assert_eq!(
        count(
            &w,
            &format!("SELECT count(*) FROM vault_items WHERE id = '{a}'")
        ),
        1
    );
}

#[test]
fn only_the_cleanup_job_runs_it_and_an_unavailable_vault_is_left_alone() {
    let w = world_with_hooks("vault-cleanup-who", Arc::new(E5::default()));
    let a = item(&w, "A");
    history(&w, "H_OLD", &a, &ago(31), 10, 0);
    for p in [user(), agent(), Principal::system_job(JobId::Maintenance)] {
        let e = w.svc.vault_cleanup(&p, Timestamp(NOW)).unwrap_err();
        assert!(
            matches!(
                e.code,
                ErrorCode::PRINCIPAL_CAPABILITY_DENIED | ErrorCode::USER_AUTHORIZATION_REQUIRED
            ),
            "{:?}",
            e.code
        );
    }
    assert!(!Capability::VaultCleanup.grant().user && !Capability::VaultCleanup.grant().agent);
    assert_eq!(count(&w, "SELECT count(*) FROM vault_item_history"), 1);

    // 不可用（keyring 没了，库还引用 LK 1）：整轮跳过，什么都不删。
    std::fs::remove_file(w.dir.join("vault").join("keyring.dpapi")).unwrap();
    let store =
        atm_store::Store::open(&w.dir.join("atm.sqlite"), atm_store::Config::default()).unwrap();
    let missing = atm_service::write::Service::new(store)
        .with_vault(Vault::open(&w.dir.join("vault"), Box::new(Fake)));
    let report = missing.vault_cleanup(&job(), Timestamp(NOW)).unwrap();
    assert_eq!(
        report,
        CleanupReport {
            skipped: true,
            ..CleanupReport::default()
        }
    );
    assert_eq!(count(&w, "SELECT count(*) FROM vault_item_history"), 1);
    // 没接上密钥库的宿主同样跳过。
    let bare = world("vault-cleanup-bare");
    assert!(
        bare.svc
            .vault_cleanup(&job(), Timestamp(NOW))
            .unwrap()
            .skipped
    );
}
