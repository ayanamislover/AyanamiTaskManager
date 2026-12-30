//! 评审派单的运行器（ATM-T-1286）：配置的合并与校验、codex / claude 的参数、用假 codex 跑通报告、失败、没写报告、
//! 超时与取消（整棵进程树结束），子进程环境剥离宿主会话与 ATM 凭证，以及 `%TEMP%` 空目录的清理边界。

#![cfg(windows)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use atm_dispatch::launch::child_env;
use atm_dispatch::process::{Native, Probe};
use atm_dispatch::reviewer::{
    self, Cancel, End, Engine, ReviewJob, ReviewerConfig, claude_arguments, codex_arguments,
};
use atm_dispatch::tmp_sweep::{self, Window};
use serde_json::{Value, json};

const FAKE_CODEX: &str = env!("CARGO_BIN_EXE_atm-fake-codex");

fn dir(name: &str) -> PathBuf {
    let d = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join("target")
        })
        .join("reviewer-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_default_is_off_and_codex_at_xhigh() {
    let d = ReviewerConfig::default();
    assert_eq!(
        d.to_json(),
        json!({ "enabled": false, "engine": "codex", "model": null, "effort": null, "timeoutMinutes": 60 })
    );
    assert!(d.is_valid());
    let args = codex_arguments(&d, Path::new(r"R:\repo"), Path::new(r"R:\out\r1.md")).unwrap();
    assert_eq!(
        args,
        [
            "exec",
            "-m",
            "gpt-6.3-astra",
            "-c",
            "model_reasoning_effort=xhigh",
            "-s",
            "read-only",
            "-C",
            r"R:\repo",
            "--output-last-message",
            r"R:\out\r1.md",
            "-",
        ]
    );
    assert_eq!(
        claude_arguments(&d).unwrap(),
        ["-p", "--permission-mode", "plan", "--output-format", "text"]
    );
}

#[test]
fn patches_merge_strictly_and_switching_engine_resets_model_and_effort() {
    let d = ReviewerConfig::default();
    let c = d
        .merge(
            &json!({ "enabled": true, "model": "gpt-7", "effort": "high", "timeoutMinutes": 30 }),
        )
        .unwrap();
    assert!(c.enabled);
    assert_eq!(
        (c.model.as_deref(), c.effort.as_deref(), c.timeout_minutes),
        (Some("gpt-7"), Some("high"), 30)
    );
    let claude = c.merge(&json!({ "engine": "claude" })).unwrap();
    assert_eq!(claude.engine, Engine::Claude);
    assert_eq!(
        (claude.model.as_deref(), claude.effort.as_deref()),
        (None, None)
    );
    // 同一个补丁里给了评审方与强度：强度按新评审方校验。
    let max = c
        .merge(&json!({ "effort": "max", "engine": "claude" }))
        .unwrap();
    assert_eq!(max.effort.as_deref(), Some("max"));
    assert_eq!(
        claude_arguments(&max).unwrap(),
        [
            "-p",
            "--permission-mode",
            "plan",
            "--output-format",
            "text",
            "--effort",
            "max"
        ]
    );
    for bad in [
        json!({ "effort": "max" }),
        json!({ "engine": "gemini" }),
        json!({ "timeoutMinutes": 4 }),
        json!({ "timeoutMinutes": 241 }),
        json!({ "timeoutMinutes": 4294967301u64 }),
        json!({ "timeoutMinutes": "30" }),
        json!({ "model": "a b" }),
        json!({ "enabled": 1 }),
        json!({ "extra": true }),
        json!([1]),
    ] {
        assert!(d.merge(&bad).is_err(), "{bad}");
    }
    assert_eq!(ReviewerConfig::from_stored(&json!({ "engine": 5 })), d);
    assert_eq!(ReviewerConfig::from_stored(&Value::Null), d);
    assert_eq!(
        ReviewerConfig::from_stored(&c.to_json()),
        c,
        "what is stored reads back the same"
    );
}

struct Lab {
    dir: PathBuf,
    config: ReviewerConfig,
    env: Vec<(OsString, OsString)>,
}

impl Lab {
    fn new(name: &str, mode: &str) -> Lab {
        let dir = dir(name);
        std::fs::create_dir_all(dir.join("temp")).unwrap();
        // 宿主环境里有宿主会话与 ATM 凭证：子进程环境里都不该有。
        let mut base: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(k, _)| {
                let k = k.to_string_lossy().to_ascii_uppercase();
                k != "TEMP" && k != "TMP"
            })
            .collect();
        base.extend([
            ("CLAUDECODE".into(), "1".into()),
            (
                "AYANAMI_TASK_USER_TOKEN".into(),
                "not-for-the-reviewer".into(),
            ),
            ("TEMP".into(), dir.join("temp").into_os_string()),
            ("TMP".into(), dir.join("temp").into_os_string()),
            ("FAKE_CODEX_MODE".into(), mode.into()),
            (
                "FAKE_CODEX_DUMP".into(),
                dir.join("dump.json").into_os_string(),
            ),
        ]);
        let env = child_env(&base, "review-run-1");
        Lab {
            dir,
            config: ReviewerConfig::default(),
            env,
        }
    }

    fn run(&self, timeout: Duration, cancel: &Cancel) -> reviewer::RunResult {
        let (report, out, err) = (
            self.dir.join("report.md"),
            self.dir.join("out.log"),
            self.dir.join("err.log"),
        );
        let job = ReviewJob {
            program: Path::new(FAKE_CODEX),
            config: &self.config,
            cwd: &self.dir,
            prompt: "你是独立评审方。",
            report: &report,
            stdout_log: &out,
            stderr_log: &err,
            env: &self.env,
            comspec: None,
        };
        reviewer::run(&Native, &Native, &job, timeout, cancel)
    }

    fn dump(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join("dump.json")).unwrap()).unwrap()
    }
}

#[test]
fn a_codex_review_reads_the_prompt_from_stdin_and_its_report_comes_back() {
    let lab = Lab::new("report", "report");
    std::fs::write(lab.dir.join("report.md"), "stale report of an earlier run").unwrap();
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert_eq!(r.end, End::Exited(0));
    assert!(
        r.report.as_deref().unwrap().starts_with("结论：APPROVED"),
        "{r:?}"
    );
    let dump = lab.dump();
    assert_eq!(dump["stdin"], "你是独立评审方。");
    let args: Vec<&str> = dump["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(
        &args[..7],
        [
            "exec",
            "-m",
            "gpt-6.3-astra",
            "-c",
            "model_reasoning_effort=xhigh",
            "-s",
            "read-only"
        ]
    );
    let env: Vec<&str> = dump["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(
        !env.iter().any(|k| k.eq_ignore_ascii_case("CLAUDECODE")),
        "{env:?}"
    );
    assert!(
        !env.iter()
            .any(|k| k.eq_ignore_ascii_case("AYANAMI_TASK_USER_TOKEN")),
        "{env:?}"
    );
}

#[test]
fn a_claude_reviewer_reports_on_stdout() {
    let mut lab = Lab::new("claude", "report");
    lab.config = lab.config.merge(&json!({ "engine": "claude" })).unwrap();
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert_eq!(r.end, End::Exited(0));
    assert!(
        r.report.as_deref().unwrap().starts_with("结论：APPROVED"),
        "{r:?}"
    );
    assert!(!lab.dir.join("report.md").exists());
}

#[test]
fn a_failed_or_silent_reviewer_has_no_report() {
    let lab = Lab::new("fail", "fail");
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert_eq!((r.end, r.report), (End::Exited(3), None));
    let lab = Lab::new("silent", "no-report");
    // 上一次运行留下的报告不能被当成这一次的。
    std::fs::write(lab.dir.join("report.md"), "结论：APPROVED\n").unwrap();
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert_eq!((r.end, r.report), (End::Exited(0), None));
}

#[test]
fn a_bad_command_never_starts() {
    let mut lab = Lab::new("bad", "report");
    lab.config.model = Some("a b".into());
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert!(matches!(r.end, End::NotStarted(_)), "{r:?}");
    assert_eq!((r.pid, r.report), (None, None));
    assert!(!lab.dir.join("dump.json").exists());
}

#[test]
fn timeout_and_cancel_end_the_whole_process_tree() {
    let lab = Lab::new("slow", "slow");
    let r = lab.run(Duration::from_secs(1), &Cancel::default());
    assert_eq!(r.end, End::TimedOut);
    assert!(r.elapsed < Duration::from_secs(30), "{:?}", r.elapsed);
    assert!(!Native.is_alive(r.pid.unwrap()));

    let lab = Lab::new("cancel", "slow");
    let cancel = Cancel::default();
    let later = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        later.cancel();
    });
    let r = lab.run(Duration::from_secs(600), &cancel);
    t.join().unwrap();
    assert_eq!(r.end, End::Cancelled);
    assert!(r.elapsed < Duration::from_secs(30), "{:?}", r.elapsed);
    assert!(!Native.is_alive(r.pid.unwrap()));
}

#[test]
fn the_reviewer_s_new_empty_tmp_dir_waits_for_the_grace_period() {
    let lab = Lab::new("tmp", "tmp");
    let before = lab.dir.join("temp").join(".tmpAAAAAA");
    std::fs::create_dir(&before).unwrap();
    let r = lab.run(Duration::from_secs(60), &Cancel::default());
    assert_eq!(r.end, End::Exited(0));
    // 刚建的：还没满两分钟，留给稍后那一遍；运行前就有的不动。
    assert_eq!((r.sweep.removed, r.sweep.deferred), (0, 1), "{:?}", r.sweep);
    assert!(before.exists());
}

#[test]
fn only_new_empty_tmp_dirs_born_in_the_window_are_removed() {
    let root = dir("sweep");
    let make = |name: &str| {
        let p = root.join(name);
        std::fs::create_dir(&p).unwrap();
        p
    };
    let old = make(".tmpAAAAAA");
    let before = tmp_sweep::snapshot(&root);
    let start = SystemTime::now();
    let fresh = make(".tmpBBBBBB");
    let full = make(".tmpCCCCCC");
    std::fs::write(full.join("x"), b"x").unwrap();
    let other = make(".tmpDDDD");
    let named = make("tmpEEEEEE");
    std::fs::write(root.join(".tmpFFFFFF"), b"a file").unwrap();
    let w = Window {
        root: root.clone(),
        before,
        start,
        end: SystemTime::now(),
    };
    // 时间窗在将来：什么都不删。
    let future = Window {
        start: SystemTime::now() + Duration::from_secs(3600),
        end: SystemTime::now() + Duration::from_secs(7200),
        ..w.clone()
    };
    assert_eq!(
        tmp_sweep::sweep(&future, Duration::ZERO, SystemTime::now()).removed,
        0
    );
    let s = tmp_sweep::sweep(&w, Duration::from_secs(3600), SystemTime::now());
    assert_eq!((s.removed, s.deferred), (0, 1));
    let s = tmp_sweep::sweep(&w, Duration::ZERO, SystemTime::now());
    assert_eq!((s.removed, s.deferred), (1, 0));
    assert!(!fresh.exists());
    for kept in [&old, &full, &other, &named] {
        assert!(kept.exists(), "{}", kept.display());
    }
    assert!(root.join(".tmpFFFFFF").is_file());
    assert!(tmp_sweep::is_codex_tmp(".tmpa1B2c3"));
    for no in [
        ".tmp",
        ".tmpABCDE",
        ".tmpABCDEFG",
        ".tmpAB-DEF",
        "tmpABCDEF",
    ] {
        assert!(!tmp_sweep::is_codex_tmp(no), "{no}");
    }
}
