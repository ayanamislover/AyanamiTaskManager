//! 应用器用例（WI-04）共用的夹具：几台「机器」（各自一个库、加入同一个空间、不同 site），把一台的发件表原样
//! 交给另一台的应用器。
#![allow(dead_code)]

use atm_store::sync::apply::{self, Ctx, Incoming, Report};
use atm_store::sync::outbox;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const T: &str = "2026-12-10T00:00:00.000Z";
pub const P: &str = "P1";
/// 项目的原机器。
pub const HOME: u16 = 1;

pub fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        });
    let dir = target.join("store-tests").join(format!("apply-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 一台加入了空间、订阅了项目 P1（只有项目行，原机器 S1）的机器；`base`、`records`、`sessions` 与知识库都在捕获。
pub fn machine(name: &str, site: u16) -> Connection {
    let d = dir(name);
    let c = atm_store::open(&d.join("atm.sqlite")).unwrap();
    c.execute_batch(&format!(
        "INSERT INTO app_meta (singleton, schema_version, data_root_id, generation, instance_epoch, created_at, updated_at)
           VALUES (1, 1, 'D{site}', 'G', 'E', '{T}', '{T}');
         INSERT INTO scope_generations (gen, scope_kind, scope_id, reason, epoch, created_at) VALUES (1, 'PROJECT', '{P}', 'CREATED', 'E', '{T}');
         INSERT INTO projects (id, code, name, lifecycle, scope_gen, epoch, created_at, updated_at, home_site)
           VALUES ('{P}', 'AAA', 'n', 'ACTIVE', 1, 'E', '{T}', '{T}', {HOME});
         INSERT INTO counters (project_id, name, next_value) VALUES ('{P}', 'work_item', 1), ('{P}', 'record', 1),
           ('{P}', 'blocker', 1), ('{P}', 'objective', 1), ('{P}', 'milestone', 1), ('{P}', 'review_request', 1),
           ('{P}', 'review_submission', 1);
         INSERT INTO sync_space (singleton, space_id, device_id, site, inc, level, hlc, state, joined_at)
           VALUES (1, 'SP', 'pc-00000000000{site}', {site}, '{:016x}', 1, '0000000000000000', 'ACTIVE', '{T}');
         INSERT INTO sync_projects (project_id, p_hash, state) VALUES ('{P}', 'h', 'ACTIVE');
         INSERT INTO sync_scope VALUES ('{P}', 'base'), ('{P}', 'records'), ('{P}', 'sessions'), ('', 'kb');",
        0x9f3c_2a7b_10e4_d500u64 + u64::from(site)
    ))
    .unwrap();
    c
}

/// 在一个事务里做 `sql`、flush、提交（本机写入）。
pub fn write(c: &mut Connection, sql: &str) {
    let tx = c.transaction().unwrap();
    tx.execute_batch(sql).unwrap();
    atm_store::sync::flush(&tx).unwrap();
    tx.commit().unwrap();
}

/// 一台机器发件表里的全部记录：`(stream, Incoming)`，按 seq。
pub fn sent(c: &Connection) -> Vec<(String, Incoming)> {
    c.prepare("SELECT stream, tx_json FROM sync_outbox ORDER BY seq")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(|row| {
            let (stream, json) = row.unwrap();
            let (rec, blocks) = outbox::wire(&json).unwrap();
            (
                stream,
                Incoming {
                    rec,
                    blocks: blocks.into_iter().map(Some).collect(),
                },
            )
        })
        .collect()
}

pub fn ctx() -> Ctx {
    Ctx::now()
}

/// 把 `records` 交给 `to`（照给定顺序）并应用。
pub fn deliver(to: &mut Connection, records: &[(String, Incoming)], ctx: &Ctx) -> Report {
    {
        let tx = to.transaction().unwrap();
        for (stream, inc) in records {
            apply::receive(&tx, P, stream, inc, ctx).unwrap();
        }
        tx.commit().unwrap();
    }
    apply::apply_ready(to, ctx).unwrap()
}

/// 把 `from` 发件表里的全部记录交给 `to` 并应用。
pub fn sync(from: &Connection, to: &mut Connection) -> Report {
    deliver(to, &sent(from), &ctx())
}

pub fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// 原始头版本：单元键 → (rev, deleted, 镜像)。
pub fn heads(c: &Connection) -> BTreeMap<String, (String, bool, Option<String>)> {
    c.prepare("SELECT unit_key, rev, deleted, mirror_json FROM sync_heads WHERE project_id = ?1")
        .unwrap()
        .query_map([P], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// 一张表按 `cols` 读出的全部行（排序后），比较两台机器的业务表用。
pub fn rows(c: &Connection, table: &str, cols: &str) -> Vec<String> {
    let mut v: Vec<String> = c
        .prepare(&format!(
            "SELECT json_array({cols}) FROM {table} WHERE project_id = ?1"
        ))
        .unwrap()
        .query_map([P], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    v.sort();
    v
}

pub fn inbox(c: &Connection) -> Vec<(String, i64, String, Option<String>)> {
    c.prepare("SELECT stream, q, state, stage_reason FROM sync_inbox ORDER BY stream, q")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

pub fn streams(c: &Connection, stream: &str) -> (i64, i64, Vec<i64>) {
    let (r, a) = c
        .query_row(
            "SELECT received_q, applied_q FROM sync_streams WHERE project_id = ?1 AND stream = ?2",
            [P, stream],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    let extra = c
        .prepare(
            "SELECT q FROM sync_applied_extra WHERE project_id = ?1 AND stream = ?2 ORDER BY q",
        )
        .unwrap()
        .query_map([P, stream], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (r, a, extra)
}
