//! 评审派单的运行器（ATM-T-1286，ATM-D-802 / ATM-D-803）：把一轮复核交给外部评审方——默认 codex（只读沙箱），
//! 也可以是 claude（plan 模式，只读）——等它写完报告，超时或取消时结束整棵进程树，最后清理它留在 `%TEMP%` 的空目录。
//!
//! 和 Claude 派单器（[`crate::dispatcher`]）分开：评审方不登录 ATM、不领任务，只产出一份报告；结论由 ATM 解析后
//! 代为提交（[`crate::review_report`]）。复用的是同一套进程拉起、命令行转义与子进程环境剥离。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::config::{EFFORTS, model_ok};
use crate::errors::{DispatchError, invalid};
use crate::launch::{LaunchCommand, launch_command};
use crate::process::{Child, Probe, SpawnRequest, Spawner};
use crate::tmp_sweep::{self, Sweep, Window};

/// 评审方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Codex,
    Claude,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Codex => "codex",
            Engine::Claude => "claude",
        }
    }

    fn parse(s: &str) -> Option<Engine> {
        match s {
            "codex" => Some(Engine::Codex),
            "claude" => Some(Engine::Claude),
            _ => None,
        }
    }

    /// 这个评审方认的推理强度。
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Engine::Codex => &["minimal", "low", "medium", "high", "xhigh"],
            Engine::Claude => EFFORTS,
        }
    }
}

/// codex 不指定模型时用的模型与推理强度（用户 2026-12-12 指定的评审配置）。
pub const CODEX_DEFAULT_MODEL: &str = "gpt-6.3-astra";
pub const CODEX_DEFAULT_EFFORT: &str = "xhigh";
/// 单轮评审的时限（分钟）：默认与取值范围。
pub const TIMEOUT_DEFAULT: u32 = 60;
pub const TIMEOUT_RANGE: std::ops::RangeInclusive<u32> = 5..=240;
/// 报告最多读这么多字节（更长的截断；正常报告几十 KB）。
pub const REPORT_MAX: u64 = 2 * 1024 * 1024;

/// 评审派单的配置（设置里的 `review.dispatch`）。默认关闭：打开之后 Agent 发起的复核才会自动派出去。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewerConfig {
    pub enabled: bool,
    pub engine: Engine,
    /// `None`：codex 用 [`CODEX_DEFAULT_MODEL`]，claude 用它自己的默认。
    pub model: Option<String>,
    /// `None`：codex 用 [`CODEX_DEFAULT_EFFORT`]，claude 不传。
    pub effort: Option<String>,
    pub timeout_minutes: u32,
}

impl Default for ReviewerConfig {
    fn default() -> Self {
        ReviewerConfig {
            enabled: false,
            engine: Engine::Codex,
            model: None,
            effort: None,
            timeout_minutes: TIMEOUT_DEFAULT,
        }
    }
}

fn issue(path: &str, message: &str) -> Value {
    json!({ "path": path, "message": message })
}

impl ReviewerConfig {
    pub fn to_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "engine": self.engine.as_str(),
            "model": self.model,
            "effort": self.effort,
            "timeoutMinutes": self.timeout_minutes,
        })
    }

    pub fn is_valid(&self) -> bool {
        self.model.as_deref().is_none_or(model_ok)
            && self
                .effort
                .as_deref()
                .is_none_or(|e| self.engine.efforts().contains(&e))
            && TIMEOUT_RANGE.contains(&self.timeout_minutes)
    }

    /// 库里存的值：形状不对或取值越界就回退默认（关闭）。
    pub fn from_stored(value: &Value) -> ReviewerConfig {
        ReviewerConfig::default().merge(value).unwrap_or_default()
    }

    /// strict 合并：多一个键、类型或取值不对都整份拒绝。换评审方时没一起给的 model / effort 回到默认。
    pub fn merge(&self, patch: &Value) -> Result<ReviewerConfig, DispatchError> {
        let Some(fields) = patch.as_object() else {
            return Err(invalid("评审派单配置必须是对象"));
        };
        let mut next = self.clone();
        let mut problems = Vec::new();
        if let Some(engine) = fields.get("engine") {
            match engine.as_str().and_then(Engine::parse) {
                Some(e) => {
                    if e != next.engine {
                        next.model = None;
                        next.effort = None;
                    }
                    next.engine = e;
                }
                None => problems.push(issue("engine", "只能是 codex 或 claude")),
            }
        }
        for (name, value) in fields {
            match name.as_str() {
                "engine" => {}
                "enabled" => match value.as_bool() {
                    Some(b) => next.enabled = b,
                    None => problems.push(issue(name, "必须是布尔值")),
                },
                "model" => match value {
                    Value::Null => next.model = None,
                    Value::String(m) if model_ok(m) => next.model = Some(m.clone()),
                    _ => problems.push(issue(name, "只能包含字母、数字与 ._-，最长 64 个字符")),
                },
                "effort" => match value {
                    Value::Null => next.effort = None,
                    Value::String(e) if next.engine.efforts().contains(&e.as_str()) => {
                        next.effort = Some(e.clone())
                    }
                    _ => problems.push(issue(name, "这个评审方不支持这个推理强度")),
                },
                "timeoutMinutes" => match value.as_u64() {
                    Some(n) if n <= 240 && TIMEOUT_RANGE.contains(&(n as u32)) => {
                        next.timeout_minutes = n as u32
                    }
                    _ => problems.push(issue(name, "必须是 5 到 240 的整数")),
                },
                _ => problems.push(issue(name, "未知字段")),
            }
        }
        if problems.is_empty() {
            Ok(next)
        } else {
            problems.truncate(20);
            Err(invalid("评审派单配置不合法").detail("issues", Value::Array(problems)))
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.timeout_minutes) * 60)
    }
}

/// `codex exec` 的参数：只读沙箱、在 `cwd` 里看代码、最终回答写进 `report`，提示从 stdin 读。
/// 推理强度不加引号（`-c` 的值不是合法 TOML 时 codex 当字符串用），经 cmd.exe 转发也没有要转义的引号。
pub fn codex_arguments(
    config: &ReviewerConfig,
    cwd: &Path,
    report: &Path,
) -> Result<Vec<String>, DispatchError> {
    let model = config.model.as_deref().unwrap_or(CODEX_DEFAULT_MODEL);
    let effort = config.effort.as_deref().unwrap_or(CODEX_DEFAULT_EFFORT);
    if !model_ok(model) {
        return Err(invalid("model 只能包含字母、数字与 ._-"));
    }
    if !Engine::Codex.efforts().contains(&effort) {
        return Err(invalid("effort 不合法"));
    }
    Ok(vec![
        "exec".into(),
        "-m".into(),
        model.into(),
        "-c".into(),
        format!("model_reasoning_effort={effort}"),
        "-s".into(),
        "read-only".into(),
        "-C".into(),
        cwd.to_string_lossy().into_owned(),
        "--output-last-message".into(),
        report.to_string_lossy().into_owned(),
        "-".into(),
    ])
}

/// `claude -p` 的评审参数：plan 模式（只读），纯文本输出，最终回答就是 stdout。
pub fn claude_arguments(config: &ReviewerConfig) -> Result<Vec<String>, DispatchError> {
    let mut args: Vec<String> = ["-p", "--permission-mode", "plan", "--output-format", "text"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    if let Some(model) = &config.model {
        if !model_ok(model) {
            return Err(invalid("model 只能包含字母、数字与 ._-"));
        }
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &config.effort {
        if !EFFORTS.contains(&effort.as_str()) {
            return Err(invalid("effort 不合法"));
        }
        args.extend(["--effort".into(), effort.clone()]);
    }
    Ok(args)
}

/// 一次评审要的东西。日志与报告的目录由调用方准备（不能是 `%TEMP%` 根）。
pub struct ReviewJob<'a> {
    pub program: &'a Path,
    pub config: &'a ReviewerConfig,
    pub cwd: &'a Path,
    pub prompt: &'a str,
    /// codex 的 `--output-last-message`；claude 的报告就是 stdout 日志。
    pub report: &'a Path,
    pub stdout_log: &'a Path,
    pub stderr_log: &'a Path,
    pub env: &'a [(OsString, OsString)],
    pub comspec: Option<&'a Path>,
}

impl ReviewJob<'_> {
    /// 报告落在哪个文件。
    pub fn report_file(&self) -> &Path {
        match self.config.engine {
            Engine::Codex => self.report,
            Engine::Claude => self.stdout_log,
        }
    }

    pub fn command(&self) -> Result<LaunchCommand, DispatchError> {
        let args = match self.config.engine {
            Engine::Codex => codex_arguments(self.config, self.cwd, self.report)?,
            Engine::Claude => claude_arguments(self.config)?,
        };
        launch_command(self.program, &args, self.comspec)
    }
}

/// 进程怎么结束的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Exited(i64),
    TimedOut,
    Cancelled,
    /// 起不来（命令不合法、拉起失败）。
    NotStarted(String),
}

#[derive(Clone, Debug)]
pub struct RunResult {
    pub end: End,
    /// 报告原文（读不到、空文件是 `None`）。
    pub report: Option<String>,
    pub sweep: Sweep,
    pub pid: Option<u32>,
    pub elapsed: Duration,
}

/// 取消开关：另一个线程置位后，运行中的评审结束整棵进程树并以 [`End::Cancelled`] 返回。
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

const WAIT_SLICE: Duration = Duration::from_millis(500);

fn read_report(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(REPORT_MAX + 1).read_to_end(&mut bytes).ok()?;
    // 超过上限的报告不截断着用：截掉的部分可能正是阻塞项（peer R1-11）。
    if bytes.len() as u64 > REPORT_MAX {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

/// 跑一次评审，阻塞到进程结束、超时或取消。之后清理本次新增的空 `.tmpXXXXXX`（满两分钟的当场删，
/// 其余稍后再删一遍）。
pub fn run(
    spawner: &dyn Spawner,
    probe: &dyn Probe,
    job: &ReviewJob<'_>,
    timeout: Duration,
    cancel: &Cancel,
) -> RunResult {
    let started = Instant::now();
    let root = tmp_sweep::temp_root(job.env);
    let window_start = SystemTime::now();
    let before = tmp_sweep::snapshot(&root);
    // 上一次同名运行的报告不能被当成这一次的：删不掉就不跑（peer R1-11）。
    let stale = match std::fs::remove_file(job.report_file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Some(format!(
            "删不掉上一次留下的报告 {}：{e}",
            job.report_file().display()
        )),
        _ => None,
    };
    let (end, pid) = match stale.map_or_else(|| job.command(), |m| Err(invalid(m))) {
        Err(e) => (End::NotStarted(e.message), None),
        Ok(command) => match spawner.spawn(&SpawnRequest {
            command: &command,
            cwd: job.cwd,
            env: job.env,
            stdout_log: job.stdout_log,
            stderr_log: job.stderr_log,
            stdin: job.prompt.as_bytes(),
        }) {
            Err(e) => (End::NotStarted(e.to_string()), None),
            Ok(child) => {
                let pid = child.pid();
                (
                    supervise(probe, child.as_ref(), timeout, cancel, started),
                    Some(pid),
                )
            }
        },
    };
    let window = Window {
        root: PathBuf::from(&root),
        before,
        start: window_start,
        end: SystemTime::now(),
    };
    let sweep = tmp_sweep::sweep(&window, tmp_sweep::GRACE, SystemTime::now());
    if sweep.deferred > 0 {
        tmp_sweep::sweep_later(window, tmp_sweep::GRACE);
    }
    let report = match end {
        End::NotStarted(_) => None,
        _ => read_report(job.report_file()),
    };
    RunResult {
        end,
        report,
        sweep,
        pid,
        elapsed: started.elapsed(),
    }
}

fn supervise(
    probe: &dyn Probe,
    child: &dyn Child,
    timeout: Duration,
    cancel: &Cancel,
    started: Instant,
) -> End {
    loop {
        if let Some(code) = child.wait(Some(WAIT_SLICE)) {
            return End::Exited(code);
        }
        let end = if cancel.is_cancelled() {
            End::Cancelled
        } else if started.elapsed() >= timeout {
            End::TimedOut
        } else {
            continue;
        };
        // 句柄在手：PID 不会被系统回收再分配，结束的一定是这棵树。
        let _ = probe.kill_tree(child.pid());
        let _ = child.wait(Some(Duration::from_secs(15)));
        return end;
    }
}
