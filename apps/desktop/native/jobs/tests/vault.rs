//! job `vault.cleanup`（ADR-020 §7.4；规格 §6.13；评审 r1 P1-04）：线程过 `first` 跑第一轮（宿主启动时），之后
//! 每 `every` 一轮；停下立刻返回。清理本身的规则在 `service/tests/vault_cleanup.rs`。

#[path = "../../service/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use atm_jobs::vault::VaultCleanup;
use atm_service::vault::Vault;
use atm_service::vault::items::NewItem;
use atm_vault::keyfile::Sealer;
use atm_vault::local::Kind;
use atm_vault::secret::{SecretBytes, SecretText};
use support::*;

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

#[test]
fn the_cleanup_thread_runs_at_start_then_hourly_and_stops() {
    let w = world_built("vault-cleanup-thread", None, None, |svc, dir| {
        svc.with_vault(Vault::open(&dir.join("vault"), Box::new(Fake)))
    });
    let svc = Arc::new(w.svc);
    let id = svc
        .vault_create_item(
            &user(),
            NewItem {
                name: "A".into(),
                kind: Kind::Env,
                value: SecretBytes::new(b"v".to_vec()),
                note: SecretText::default(),
                sync: false,
                group: String::new(),
            },
        )
        .unwrap()
        .id;
    // 一条 40 天前的历史：第一轮就该删掉。
    svc.store()
        .write(move |tx| {
            tx.execute(
                "INSERT INTO vault_item_history (id, item_id, name, kind, reason, lk_ver, nonce, cipher, bytes, pinned,
                                                 created_at, expires_at)
                 SELECT 'H_OLD', id, name, kind, 'OVERWRITTEN', lk_ver, nonce, cipher, 1, 0,
                        '2020-01-01T00:00:00.000Z', '2020-01-31T00:00:00.000Z'
                 FROM vault_items WHERE id = ?1",
                [&id],
            )
        })
        .unwrap();
    let count = |svc: &atm_service::write::Service| -> i64 {
        svc.store()
            .read(|tx| tx.query_row("SELECT count(*) FROM vault_item_history", [], |r| r.get(0)))
            .unwrap()
    };
    let early = VaultCleanup::start(
        svc.clone(),
        Duration::from_secs(60),
        Duration::from_secs(3600),
    );
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    early.stop();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(count(&svc), 1, "stopped before the first round");

    let running = VaultCleanup::start(
        svc.clone(),
        Duration::from_millis(50),
        Duration::from_secs(3600),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while count(&svc) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(count(&svc), 0, "the first round removes expired history");
    let t = Instant::now();
    running.stop();
    assert!(t.elapsed() < Duration::from_secs(5));
}
