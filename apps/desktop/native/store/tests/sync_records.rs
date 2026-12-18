//! 事务记录的拆分与外置（WI-03；规格 §5.8、§5.11、§6.1.3）：大镜像外置、事件随事务（按 seq）、三种证据载荷、
//! 事件外壳上限（SYNC_EVENT_SHELL）与它的审计、超过 RECORD_MAX 时拆成连续 `q` 的几条记录且同行单元不拆开。

mod sync_support;

use atm_store::sync;
use atm_sync_protocol::desk::blob;
use atm_sync_protocol::desk::limits::{LARGE_MIRROR_BYTES, RECORD_MAX};
use atm_sync_protocol::desk::record::{Body, OpKind};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sync_support::*;

fn event(c: &Connection, seq: i64, id: &str, aggregate: &str, payload: &Value) {
    c.execute(
        "INSERT INTO events (project_id, seq, id, type, actor_type, actor_id, session_id, aggregate_type, aggregate_id,
                             correlation_id, payload_json, created_at, op_id)
         VALUES ('P1', ?1, ?2, 'work.progressed', 'AGENT', 'claude', 'S1', 'WORK_ITEM', ?3, NULL, ?4, ?5, 'op')",
        params![seq, id, aggregate, payload.to_string(), T],
    )
    .unwrap();
}

fn chunk_values(blocks: &[Vec<u8>], ks: &[u32]) -> Vec<Value> {
    ks.iter()
        .map(|k| serde_json::from_slice(&blocks[*k as usize]).unwrap())
        .collect()
}

#[test]
fn a_large_mirror_is_externalized_and_reassembles_to_the_same_jcs() {
    let mut c = synced("large-mirror");
    let big = "a".repeat(LARGE_MIRROR_BYTES + 10);
    write(
        &mut c,
        &format!("UPDATE work_items SET description = '{big}' WHERE id = 'W1'"),
    );
    let out = outbox(&c);
    let o = &out[0];
    let w1 = op(&o.rec.ops, "wic", &json!("W1")).unwrap();
    let OpKind::L {
        body: Body::External { blocks, h },
        ..
    } = &w1.kind
    else {
        panic!("{w1:?}")
    };
    assert_eq!(blocks, &vec![0], "the first block of the record");
    let text = blob::assemble(&chunk_values(&o.blocks, blocks), h).unwrap();
    let head: String = c
        .query_row(
            "SELECT mirror_json FROM sync_heads WHERE unit_key = 'wic|\"W1\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        head,
        "the head keeps the full text"
    );
    // 线上记录本身不含块明文；本机另存的 `$blocks` 不会进批。
    let raw: String = c
        .query_row("SELECT tx_json FROM sync_outbox", [], |r| r.get(0))
        .unwrap();
    assert!(raw.contains("\"$blocks\""));
    assert!(!o.rec.to_json().to_string().contains("$blocks"));
}

/// §5.11 的三种证据载荷：按 UTF-8 字节（不是字符）判断是否外置。
#[test]
fn event_payloads_are_externalized_by_utf8_bytes() {
    let mut c = synced("events");
    let evidence = |unit: &str, n: usize| -> Value {
        json!({ "evidence": (0..20).map(|_| unit.repeat(n)).collect::<Vec<_>>() })
    };
    let han = evidence("汉", 2000);
    let emoji = evidence("😀", 1000);
    let ctrl = evidence("\u{1}", 2000);
    // 与规格的表逐行核对 JCS 字节数。
    for (p, one) in [(&han, 6002usize), (&emoji, 4002), (&ctrl, 12002)] {
        let s = jcs::to_vec(&p["evidence"][0]).unwrap();
        assert_eq!(s.len(), one);
    }
    let tx = c.transaction().unwrap();
    tx.execute("UPDATE work_items SET title = 'x' WHERE id = 'W1'", [])
        .unwrap();
    event(&tx, 101, "EV3", "W1", &ctrl);
    event(&tx, 99, "EV1", "W1", &han);
    event(&tx, 100, "EV2", "W1", &emoji);
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let out = outbox(&c);
    assert_eq!(out.len(), 1);
    let o = &out[0];
    let ids: Vec<&str> = o.rec.ev.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        ["EV1", "EV2", "EV3"],
        "events follow seq order, after the ops"
    );
    assert_eq!(o.rec.ev[0]["payload"], han, "120,040 bytes stay inline");
    assert_eq!(o.rec.ev[1]["payload"], emoji, "80,040 bytes stay inline");
    let ev3 = &o.rec.ev[2];
    assert_eq!(ev3["payload"], Value::Null, "240,040 bytes go out of line");
    let po: Vec<u32> = serde_json::from_value(ev3["po"].clone()).unwrap();
    assert_eq!(po, vec![0]);
    let text = blob::assemble(&chunk_values(&o.blocks, &po), ev3["ph"].as_str().unwrap()).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&text).unwrap(), ctrl);
    // 线上形状（§5.8 示例的字段）。
    let keys: Vec<&str> = o.rec.ev[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "type",
            "actor_type",
            "actor_id",
            "session_id",
            "aggregate_type",
            "aggregate_id",
            "correlation_id",
            "payload",
            "created_at",
            "op_id"
        ]
    );
}

#[test]
fn block_numbers_run_across_ops_then_events_within_a_record() {
    let mut c = synced("block-numbers");
    let big = "b".repeat(LARGE_MIRROR_BYTES + 1);
    let tx = c.transaction().unwrap();
    tx.execute_batch(&format!(
        "UPDATE work_items SET description = '{big}' WHERE id IN ('W1', 'W2');"
    ))
    .unwrap();
    event(&tx, 50, "EVB", "W1", &json!({ "x": big }));
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let o = &outbox(&c)[0];
    let ks: Vec<Vec<u32>> = o
        .rec
        .ops
        .iter()
        .filter_map(|op| match &op.kind {
            OpKind::L {
                body: Body::External { blocks, .. },
                ..
            } => Some(blocks.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ks, vec![vec![0], vec![1]]);
    assert_eq!(o.rec.ev[0]["po"], json!([2]));
    assert_eq!(o.blocks.len(), 3);
    // 块明文里的 i 是所属镜像或载荷内的序号。
    for b in &o.blocks {
        let v: Value = serde_json::from_slice(b).unwrap();
        assert_eq!(v["i"], json!(0));
    }
}

#[test]
fn an_event_whose_shell_alone_is_too_large_fails_the_flush() {
    let mut c = synced("event-shell");
    let tx = c.transaction().unwrap();
    event(
        &tx,
        7,
        "EVX",
        &"z".repeat(LARGE_MIRROR_BYTES + 1),
        &json!({}),
    );
    let e = sync::flush(&tx).unwrap_err();
    assert_eq!(sync::internal_reason(&e), Some("SYNC_EVENT_SHELL"));
    // 没有落账：提交被否决，不会留下没进发件表的写入。
    let err = tx.commit().unwrap_err();
    assert!(
        matches!(err, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation)
    );
}

/// 事件生产路径的审计（§5.11 末尾）：除 `payload` 外，事件的列都是 ID、枚举、时间与有上限的输入——
/// `id` 是 26 位 ULID（`store/src/events.rs` 的 `ulid`），`type`、`actor_type`、`aggregate_type` 是代码里的常量，
/// `actor_id`、`session_id`、`op_id` 来自 Agent 输入（`http/src/tools.rs` 的上限 128）或服务生成的 ID，
/// `aggregate_id`、`correlation_id` 是实体 ID，`created_at` 是时间戳。全部自由文本（摘要、证据、说明）都在
/// `payload` 里。这里把每个短列放大到上限的 4 倍、并且全是 JCS 转义最长的字符，外壳仍远小于外置阈值。
#[test]
fn the_worst_case_event_shell_stays_below_the_external_threshold() {
    let worst = "\u{1}".repeat(4 * 128);
    let shell = json!({
        "id": "Z".repeat(26),
        "type": worst, "actor_type": worst, "actor_id": worst, "session_id": worst,
        "aggregate_type": worst, "aggregate_id": worst, "correlation_id": worst,
        "payload": null, "created_at": worst, "op_id": worst,
        "po": (0..1000).collect::<Vec<u32>>(), "ph": "0".repeat(64),
    });
    let len = jcs::to_vec(&shell).unwrap().len();
    assert!(len < LARGE_MIRROR_BYTES / 4, "{len}");
}

#[test]
fn an_oversized_transaction_is_split_into_contiguous_records_keeping_row_groups_together() {
    let mut c = synced("split");
    // 30 条任务，每条描述 150 KiB（低于外置阈值，内联）：合计约 4.5 MiB，超过一条记录的上限。
    let desc = "d".repeat(150 * 1024);
    let tx = c.transaction().unwrap();
    for i in 0..30 {
        tx.execute(
            "INSERT INTO work_items (project_id, id, local_no, objective_id, type, title, description, status, priority, created_at, updated_at, last_evidence_at)
             VALUES ('P1', ?1, ?2, 'OBJ', 'TASK', 't', ?3, 'BACKLOG', 'NORMAL', ?4, ?4, ?4)",
            params![format!("N{i:02}"), 100 + i, desc, T],
        )
        .unwrap();
    }
    event(&tx, 900, "EVS", "N00", &json!({ "n": 1 }));
    sync::flush(&tx).unwrap();
    tx.commit().unwrap();
    let out = outbox(&c);
    assert!(out.len() >= 2, "{}", out.len());
    let parts = out.len() as u32;
    for (i, o) in out.iter().enumerate() {
        assert_eq!(o.rec.part, i as u32);
        assert_eq!(o.rec.parts, parts);
        assert_eq!(o.q, 1 + i as i64, "contiguous q");
        assert_eq!(o.rec.ltx, out[0].rec.ltx);
        assert_eq!(o.rec.hlc, out[0].rec.hlc);
        assert!(o.rec.to_bytes().unwrap().len() <= RECORD_MAX);
    }
    // 同一行的 wic / wis / wia 在同一条记录里。
    for i in 0..30 {
        let id = json!(format!("N{i:02}"));
        let holders: Vec<u32> = out
            .iter()
            .filter(|o| o.rec.ops.iter().any(|x| x.id == id))
            .map(|o| o.rec.part)
            .collect();
        assert_eq!(holders.len(), 1, "{id} is in one record");
        let o = &out[holders[0] as usize];
        for t in ["wic", "wis", "wia"] {
            assert!(op(&o.rec.ops, t, &id).is_some(), "{t} {id}");
        }
    }
    // 事件接在最后一条记录的 op 后面。
    assert_eq!(out.last().unwrap().rec.ev.len(), 1);
    assert_eq!(
        count(
            &c,
            "SELECT applied_q FROM sync_streams WHERE project_id = 'P1'"
        ),
        parts as i64
    );
}
