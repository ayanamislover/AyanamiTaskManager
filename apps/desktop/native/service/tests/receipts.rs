//! 回执查找的裁决表（10 R3′、R7‴；R11 A3 的调用索引）。

use atm_service::receipts::{
    CallKey, ConflictReason, FixedLookup, NewReceipt, Ns, ReceiptScope, Verdict, find_call,
    find_fixed, insert,
};
use rusqlite::Connection;
use std::path::PathBuf;

const T: &str = "2026-10-03T00:00:00.000Z";

fn db(name: &str) -> Connection {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("target")
        });
    let dir = target.join("service-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let c = atm_store::open(&dir.join("atm.sqlite")).unwrap();
    c.execute_batch(&format!(
        "INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES
           (1, 'PROJECT', 'P', 'CREATED', 'E', '{T}'), (2, 'KNOWLEDGE', 'KDB', 'CREATED', 'E', '{T}');"
    ))
    .unwrap();
    c
}

fn call_receipt(
    c: &mut Connection,
    kind: &'static str,
    id: &str,
    operation: &str,
    op_id: &str,
    json: &str,
) -> rusqlite::Result<i64> {
    let tx = c.transaction()?;
    let key = CallKey {
        principal_kind: kind,
        principal_id: id.into(),
        operation: operation.into(),
    };
    let scope = ReceiptScope::global();
    let fp = format!("fp:{json}");
    let id = insert(
        &tx,
        &NewReceipt {
            scope: &scope,
            ns: None,
            call: Some(&key),
            op_id,
            operation,
            fingerprint: &fp,
            receipt_json: json,
            author_agent: None,
            author_session: None,
            actor_session_id: None,
            scope_generation: None,
            created_at: T,
        },
    )?;
    tx.commit()?;
    Ok(id)
}

/// 调用索引是四列原值的唯一索引：不拼接，含冒号也不会撞；AGENT 与 USER 互不相干。
#[test]
fn the_call_index_keeps_its_four_columns_apart() {
    let mut c = db("call-index");
    call_receipt(&mut c, "AGENT", "a:b", "session.begin", "c", "1").unwrap();
    call_receipt(&mut c, "AGENT", "a", "session.begin", "b:c", "2").unwrap();
    call_receipt(&mut c, "USER", "a:b", "session.begin", "c", "3").unwrap();
    call_receipt(&mut c, "AGENT", "a:b", "project.create", "c", "4").unwrap();
    assert!(
        call_receipt(&mut c, "AGENT", "a:b", "session.begin", "c", "5").is_err(),
        "the index is unique"
    );
    let tx = c.transaction().unwrap();
    let find = |kind: &'static str, id: &str, operation: &str, op_id: &str, json: &str| {
        let key = CallKey {
            principal_kind: kind,
            principal_id: id.into(),
            operation: operation.into(),
        };
        find_call(&tx, &key, op_id, &format!("fp:{json}")).unwrap()
    };
    let json = |v: Verdict| match v {
        Verdict::Replay(c) => c.receipt_json,
        other => panic!("{other:?}"),
    };
    for (kind, id, operation, op_id, want) in [
        ("AGENT", "a:b", "session.begin", "c", "1"),
        ("AGENT", "a", "session.begin", "b:c", "2"),
        ("USER", "a:b", "session.begin", "c", "3"),
        ("AGENT", "a:b", "project.create", "c", "4"),
    ] {
        assert_eq!(json(find(kind, id, operation, op_id, want)), want);
    }
    assert_eq!(find("AGENT", "a", "session.begin", "c", "1"), Verdict::New);
    // 同一个 op_id，请求不同：冲突。
    assert!(matches!(
        find("AGENT", "a:b", "session.begin", "c", "other"),
        Verdict::Conflict {
            reason: ConflictReason::Mismatch,
            ..
        }
    ));
    // 被按范围恢复撤销过的：先看是不是同一个请求，再看状态。
    tx.execute(
        "UPDATE idempotency_receipts SET scope_kind = 'PROJECT', scope_id = 'P', scope_generation = 1,
                state = 'TOMBSTONED', tombstoned_by_gen = 1, tombstoned_at = ?1
           WHERE receipt_json = '1'",
        [T],
    )
    .unwrap();
    assert_eq!(
        find("AGENT", "a:b", "session.begin", "c", "1"),
        Verdict::Undone { generation: 1 }
    );
    assert!(matches!(
        find("AGENT", "a:b", "session.begin", "c", "other"),
        Verdict::Conflict { .. }
    ));
}

/// 不同 scope 的回执永远不是候选。
#[test]
fn receipts_in_another_scope_are_never_candidates() {
    let mut c = db("cross-scope");
    c.execute(
        "INSERT INTO idempotency_receipts (scope_kind, scope_id, ns_kind, ns_id, op_id, operation, fp_v, fp_family,
                                           fingerprint, receipt_json, scope_generation, created_at)
         VALUES ('PROJECT', 'P', 'ACTOR', 'USER', 'x', 'record.create', 2, 'canon-v2', 'f', '{}', 1, ?1)",
        [T],
    )
    .unwrap();
    let tx = c.transaction().unwrap();
    let look = |scope: ReceiptScope| {
        let lookup = FixedLookup {
            scope: &scope,
            op_id: "x",
            operation: "record.create",
            own: Ns::actor("USER"),
            others: Vec::new(),
        };
        find_fixed(&tx, &lookup, "f").unwrap()
    };
    assert_eq!(look(ReceiptScope::project("Q")), Verdict::New);
    assert!(
        matches!(look(ReceiptScope::project("P")), Verdict::Replay(_)),
        "positive control"
    );
}
