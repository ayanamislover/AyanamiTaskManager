//! 只进日志的诊断（规格 `docs/multi-device-sync.md` §7.1：`INTERNAL_ERROR` 的 `reason`，例如 `SYNC_FLUSH_ORDER`，
//! 只在日志，不外显细节；WI-03 评审 R2-P2-03）。
//!
//! 宿主启动服务时用 [`set_sink`] 接到宿主日志（`host.log`）；没接的进程（测试、命令行工具）什么都不写。
//! 只记固定的错误码与子码，不记业务正文。

use std::sync::OnceLock;

type Sink = Box<dyn Fn(&str) + Send + Sync>;

static SINK: OnceLock<Sink> = OnceLock::new();

/// 安装进程级的日志出口（宿主调用一次）。已经装过时返回 `false`，不替换。
pub fn set_sink(sink: Sink) -> bool {
    SINK.set(sink).is_ok()
}

/// 写一行诊断（没装出口时什么都不做）。
pub fn emit(line: &str) {
    if let Some(sink) = SINK.get() {
        sink(line);
    }
}
