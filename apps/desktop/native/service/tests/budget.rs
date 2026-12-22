//! 用完时长预算的读写（ATM-T-1301）。
//!
//! 机器一时卡住，超时的那笔已经整个回滚：对 Agent 要说清「没写进去、原样重试就行」（STORE_BUSY，
//! `committed:false`），桥据此用同一个 op_id 自动重试。以前是没有出路的 `INTERNAL_ERROR: OverBudget`。

mod support;

use std::time::Duration;

use atm_domain::error::{DomainError, ErrorCode};
use atm_service::resolve::ResolveRequest;
use atm_service::session::{BeginRequest, ProjectSelector};
use atm_service::write::Service;
use atm_store::Config;
use serde_json::json;
use support::*;

/// 同一个库、换一套时长预算的第二个 Service。
fn slow(w: &World, config: Config) -> Service {
    Service::new(atm_store::Store::open(&w.dir.join("atm.sqlite"), config).unwrap())
}

fn no_time_to_write(w: &World) -> Service {
    slow(
        w,
        Config {
            write_budget: Duration::ZERO,
            ..Config::default()
        },
    )
}

fn begin(op: &str) -> BeginRequest {
    BeginRequest {
        selector: ProjectSelector {
            code: Some("ATM".into()),
            ..ProjectSelector::default()
        },
        cwd: Some("R:/repo".into()),
        op_id: Some(op.into()),
        ..BeginRequest::new("claude")
    }
}

fn assert_undone(e: &DomainError) {
    assert_eq!(e.code, ErrorCode::STORE_BUSY, "{e:?}");
    assert_eq!(e.details["committed"], json!(false), "{e:?}");
    assert!(e.message.contains("同一个 op_id"), "{e:?}");
}

#[test]
fn a_write_that_ran_out_of_time_says_it_was_undone_and_can_be_repeated() {
    let w = world("budget-write");
    let before = w.snapshot();
    let busy = no_time_to_write(&w);
    // 开会话、普通写入、建项目各走各的错误映射。
    assert_undone(&busy.begin(&agent(), begin("op-begin")).unwrap_err());
    assert_undone(
        &busy
            .create_work_items(&agent(), &w.target(Some("S1")), vec![item("超时的任务")])
            .unwrap_err(),
    );
    assert_eq!(w.snapshot(), before, "nothing was written");
    drop(busy);
    let again = w.svc.begin(&agent(), begin("op-begin")).unwrap();
    assert!(!again.replayed, "the timed-out attempt left no receipt");
}

#[test]
fn a_read_that_ran_out_of_time_can_be_repeated() {
    let w = world("budget-read");
    let busy = slow(
        &w,
        Config {
            read_budget: Duration::ZERO,
            ..Config::default()
        },
    );
    let resolve = |s: &Service| {
        s.resolve(
            &agent(),
            ResolveRequest {
                operation: "session.recover-or-begin".into(),
                selector: ProjectSelector {
                    code: Some("ATM".into()),
                    ..ProjectSelector::default()
                },
                ..ResolveRequest::default()
            },
        )
    };
    assert_eq!(resolve(&busy).unwrap_err().code, ErrorCode::STORE_BUSY);
    assert_eq!(
        busy.ui_overview(&user()).unwrap_err().code,
        ErrorCode::STORE_BUSY
    );
    drop(busy);
    resolve(&w.svc).unwrap();
}
