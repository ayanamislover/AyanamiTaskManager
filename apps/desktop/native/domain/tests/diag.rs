//! 内部错误的子码只进日志（规格 §7.1；WI-03 评审 R2-P2-03）。单独一个测试二进制：日志出口是进程级的、只能装一次。

use atm_domain::error::{Committed, DomainError, Envelope, ErrorCode, Fix};
use std::sync::Mutex;

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[test]
fn an_internal_error_reason_reaches_the_log_but_not_the_envelope() {
    assert!(atm_domain::diag::set_sink(Box::new(|line| {
        LINES.lock().unwrap().push(line.to_owned());
    })));
    let error = DomainError::new(ErrorCode::INTERNAL_ERROR, "服务内部错误")
        .reason("SYNC_FLUSH_ORDER")
        .committed(Committed::No);
    let envelope = Envelope::new(error, Committed::Unknown, None, Fix::None);
    let body = serde_json::to_string(&envelope).unwrap();
    assert!(!body.contains("SYNC_FLUSH_ORDER"), "{body}");
    assert_eq!(
        *LINES.lock().unwrap(),
        ["request failed: INTERNAL_ERROR reason=SYNC_FLUSH_ORDER committed=No"]
    );
    // 别的错误码的子码是给界面的。没有子码的内部错误也留一行，但不带说明文字：它可能带着任务内容。
    let _ = Envelope::new(
        DomainError::new(ErrorCode::VALIDATION_ERROR, "x").reason("SLUG_SYNCED"),
        Committed::No,
        None,
        Fix::None,
    );
    let _ = Envelope::new(
        DomainError::new(ErrorCode::INTERNAL_ERROR, "某个任务的标题"),
        Committed::No,
        None,
        Fix::None,
    );
    let lines = LINES.lock().unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[1],
        "request failed: INTERNAL_ERROR reason=none committed=No"
    );
    drop(lines);
    assert!(
        !atm_domain::diag::set_sink(Box::new(|_| {})),
        "installed once"
    );
}
