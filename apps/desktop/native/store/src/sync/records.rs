//! 把一个项目在本事务里累积的 op 与事件拆成事务记录、写进发件表（§5.8 拆分规则、§5.11 外置、§6.1.2 末尾）。
//!
//! - 先按业务行分组（[`super::units::group_key`]），组按顺序放进记录，**每放一组按序列化后的整条记录算大小**，
//!   超过 `RECORD_MAX` 就另起一条；事件按 `seq` 接在后面，同样逐个计入，放不下就另起一条。
//! - 镜像（或 A 单元的事实整行）的 JCS 文本超过 `LARGE_MIRROR_BYTES` 就外置：op 里写块序号 `o` 与整份文本的
//!   SHA-256 `h`；事件超过时把 `payload` 外置（`payload: null` + `po` + `ph`），外壳仍超过是 `SYNC_EVENT_SHELL`。
//!   块序号 `k` 在一条记录内按写入顺序（先 op 后事件）从 0 连续分配。
//! - 记录的大小按「`q` 取 `MAX_Q`、`part`/`parts` 取 `u32::MAX`」的外壳估算，只会比实际大，所以写出来的记录
//!   一定不超过 `RECORD_MAX`（写之前再用 `TxRecord::to_bytes` 核对一次）。
//! - 发件表的 `tx_json` 是线上记录本身；外置块的明文不在线上记录里，本机另存在同一行的 `"$blocks"`
//!   （下标 = 块序号 `k`），上传前由 [`super::outbox::wire`] 剥掉（WI-07）。

use atm_sync_protocol::desk::blob;
use atm_sync_protocol::desk::ids::{StreamId, check_q};
use atm_sync_protocol::desk::limits::{MAX_Q, RECORD_MAX};
use atm_sync_protocol::desk::record::{Body, Op, OpKind, Row, TxRecord};
use atm_sync_protocol::jcs;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::capture::Space;
use super::outbox::BLOCKS;
use super::state::TxState;
use super::{internal, protocol};

/// 一条记录正在装的内容。
#[derive(Default)]
struct Draft {
    ops: Vec<Op>,
    ev: Vec<Value>,
    blocks: Vec<Vec<u8>>,
    size: usize,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.ev.is_empty()
    }

    fn next_k(&self) -> u32 {
        u32::try_from(self.blocks.len()).unwrap_or(u32::MAX)
    }
}

fn len(v: &Value) -> rusqlite::Result<usize> {
    serde_json::to_vec(v)
        .map(|b| b.len())
        .map_err(|e| internal("SYNC_RECORD", e.to_string()))
}

/// 镜像或事实太大时外置：返回改写后的 op 与它的块明文；`k0` 是这条记录里下一个块序号。
fn externalize(op: &Op, k0: u32) -> rusqlite::Result<(Op, Vec<Vec<u8>>)> {
    let content = match &op.kind {
        OpKind::L {
            body: Body::Mirror(m),
            ..
        } => m,
        OpKind::A {
            row: Row::Inline(a),
            ..
        } => a,
        _ => return Ok((op.clone(), Vec::new())),
    };
    let text = jcs::to_vec(&Value::Object(content.clone())).map_err(protocol)?;
    if !blob::needs_external(text.len()) {
        return Ok((op.clone(), Vec::new()));
    }
    let chunks = blob::split(&text).map_err(protocol)?;
    let n = u32::try_from(chunks.plaintexts.len()).map_err(|_| internal("SYNC_RECORD", "块数"))?;
    let blocks: Vec<u32> = (k0..k0 + n).collect();
    let mut out = op.clone();
    match &mut out.kind {
        OpKind::L { body, .. } => {
            *body = Body::External {
                blocks,
                h: chunks.h,
            }
        }
        OpKind::A { row, .. } => {
            *row = Row::External {
                blocks,
                h: chunks.h,
            }
        }
        OpKind::M { .. } => {}
    }
    Ok((out, chunks.plaintexts))
}

/// 事件太大时外置载荷（§5.11）；外壳本身仍太大是 `SYNC_EVENT_SHELL`。
fn event_wire(ev: &Value, k0: u32) -> rusqlite::Result<(Value, Vec<Vec<u8>>)> {
    let whole = jcs::to_vec(ev).map_err(protocol)?;
    if !blob::needs_external(whole.len()) {
        return Ok((ev.clone(), Vec::new()));
    }
    let payload = jcs::to_vec(&ev["payload"]).map_err(protocol)?;
    let chunks = blob::split(&payload).map_err(protocol)?;
    let n = u32::try_from(chunks.plaintexts.len()).map_err(|_| internal("SYNC_RECORD", "块数"))?;
    let mut shell = ev.clone();
    shell["payload"] = Value::Null;
    shell["po"] = json!((k0..k0 + n).collect::<Vec<u32>>());
    shell["ph"] = json!(chunks.h);
    let shell_len = jcs::to_vec(&shell).map_err(protocol)?.len();
    if blob::needs_external(shell_len) {
        return Err(internal(
            "SYNC_EVENT_SHELL",
            format!(
                "事件 {} 去掉载荷后仍有 {shell_len} 字节",
                ev["id"].as_str().unwrap_or("?")
            ),
        ));
    }
    Ok((shell, chunks.plaintexts))
}

fn empty_record(hlc: &str, ltx: &str, pv: u32) -> rusqlite::Result<TxRecord> {
    Ok(TxRecord {
        q: MAX_Q,
        hlc: atm_sync_protocol::desk::ids::Hlc::parse(hlc).map_err(protocol)?,
        ltx: ltx.to_owned(),
        part: u32::MAX,
        parts: u32::MAX,
        ops: Vec::new(),
        ev: Vec::new(),
        crit: Vec::new(),
        pv,
        extra: Map::new(),
    })
}

/// 拆分：返回各条记录的 op、事件与块明文（`q`、`part` 在写入时填）。
fn split(groups: Vec<Vec<&Op>>, events: Vec<&Value>, shell: usize) -> rusqlite::Result<Vec<Draft>> {
    let mut out: Vec<Draft> = Vec::new();
    let mut cur = Draft {
        size: shell,
        ..Draft::default()
    };
    for group in groups {
        let place = |d: &Draft| -> rusqlite::Result<(Vec<Op>, Vec<Vec<u8>>, usize)> {
            let mut k = d.next_k();
            let (mut ops, mut blocks, mut add) = (Vec::new(), Vec::new(), 0usize);
            for op in &group {
                let (wire, b) = externalize(op, k)?;
                k += u32::try_from(b.len()).unwrap_or(u32::MAX);
                add += len(&wire.to_json())? + 1;
                ops.push(wire);
                blocks.extend(b);
            }
            Ok((ops, blocks, add))
        };
        let mut placed = place(&cur)?;
        if !cur.is_empty() && cur.size + placed.2 > RECORD_MAX {
            out.push(std::mem::replace(
                &mut cur,
                Draft {
                    size: shell,
                    ..Draft::default()
                },
            ));
            placed = place(&cur)?;
        }
        cur.ops.extend(placed.0);
        cur.blocks.extend(placed.1);
        cur.size += placed.2;
    }
    for ev in events {
        let place = |d: &Draft| -> rusqlite::Result<(Value, Vec<Vec<u8>>, usize)> {
            let (wire, b) = event_wire(ev, d.next_k())?;
            let add = len(&wire)? + 1;
            Ok((wire, b, add))
        };
        let mut placed = place(&cur)?;
        if !cur.is_empty() && cur.size + placed.2 > RECORD_MAX {
            out.push(std::mem::replace(
                &mut cur,
                Draft {
                    size: shell,
                    ..Draft::default()
                },
            ));
            placed = place(&cur)?;
        }
        cur.ev.push(placed.0);
        cur.blocks.extend(placed.1);
        cur.size += placed.2;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

fn stream_q(conn: &Connection, project: &str, stream: &str) -> rusqlite::Result<u64> {
    let applied: i64 = conn
        .query_row(
            "SELECT applied_q FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
            [project, stream],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let used: i64 = conn.query_row(
        "SELECT coalesce(max(q), 0) FROM sync_outbox WHERE project_id = ?1 AND stream = ?2",
        [project, stream],
        |r| r.get(0),
    )?;
    Ok(u64::try_from(applied.max(used)).unwrap_or(0))
}

/// 重写本事务在 `project` 的全部记录（§6.1.2：每次 flush 整体重算，`q` 从本事务的 `q0` 起连续）。
pub(crate) fn write(
    conn: &Connection,
    st: &mut TxState,
    space: &Space,
    project: &str,
) -> rusqlite::Result<()> {
    let (Some(ltx), Some(hlc)) = (st.ltx.clone(), st.hlc) else {
        return Err(internal("SYNC_STATE", "flush 没有分配 ltx 与 hlc"));
    };
    let hlc = hlc.to_string();
    let inc = atm_sync_protocol::desk::ids::Inc::parse(&space.inc).map_err(protocol)?;
    let stream = StreamId {
        site: space.site,
        inc,
    }
    .to_string();
    let groups = st.ops.get(project).map(|o| o.groups()).unwrap_or_default();
    let events: Vec<&Value> = st
        .ev
        .get(project)
        .map(|e| e.values().collect())
        .unwrap_or_default();
    let shell = len(&empty_record(&hlc, &ltx, space.level)?.to_json())?;
    let drafts = split(groups, events, shell)?;
    if drafts.is_empty() {
        // 重算后这个项目没有要发的了（全部暂扣，或改回了原值）：撤掉本事务先前写的记录，流的水位退回去。
        conn.execute(
            "DELETE FROM sync_outbox WHERE ltx = ?1 AND project_id = ?2",
            [&ltx, project],
        )?;
        if let Some(q0) = st.q0.get(project) {
            conn.execute(
                "UPDATE sync_streams SET applied_q = ?3 WHERE project_id = ?1 AND stream = ?2",
                params![project, stream, i64::try_from(q0 - 1).unwrap_or(i64::MAX)],
            )?;
        }
        return Ok(());
    }
    let q0 = match st.q0.get(project) {
        Some(q) => *q,
        None => {
            let q = stream_q(conn, project, &stream)? + 1;
            st.q0.insert(project.to_owned(), q);
            q
        }
    };
    conn.execute(
        "DELETE FROM sync_outbox WHERE ltx = ?1 AND project_id = ?2",
        [&ltx, project],
    )?;
    let parts = u32::try_from(drafts.len()).map_err(|_| internal("SYNC_RECORD", "记录数"))?;
    for (part, d) in drafts.into_iter().enumerate() {
        let part = u32::try_from(part).map_err(|_| internal("SYNC_RECORD", "记录数"))?;
        let q = check_q(q0 + u64::from(part)).map_err(protocol)?;
        let mut rec = empty_record(&hlc, &ltx, space.level)?;
        rec.q = q;
        rec.part = part;
        rec.parts = parts;
        rec.ops = d.ops;
        rec.ev = d.ev;
        rec.to_bytes().map_err(protocol)?;
        let mut json = rec.to_json();
        if !d.blocks.is_empty() {
            let blocks = d
                .blocks
                .into_iter()
                .map(|b| String::from_utf8(b).map(Value::String))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| internal("SYNC_RECORD", "块明文不是 UTF-8"))?;
            json[BLOCKS] = Value::Array(blocks);
        }
        conn.execute(
            "INSERT INTO sync_outbox (ltx, project_id, part, hlc, time_source, tx_json, stream, q, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'PENDING', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![
                ltx,
                project,
                part,
                hlc,
                st.source.as_str(),
                json.to_string(),
                stream,
                i64::try_from(q).unwrap_or(i64::MAX)
            ],
        )?;
    }
    let last = q0 + u64::from(parts) - 1;
    conn.execute(
        "INSERT INTO sync_streams (project_id, stream, applied_q) VALUES (?1, ?2, ?3)
         ON CONFLICT (project_id, stream) DO UPDATE SET applied_q = excluded.applied_q",
        params![project, stream, i64::try_from(last).unwrap_or(i64::MAX)],
    )?;
    Ok(())
}
