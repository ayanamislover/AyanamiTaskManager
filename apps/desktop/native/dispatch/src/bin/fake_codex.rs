//! 用例里当作 codex 拉起的假程序（评审派单，ATM-T-1286），模拟 `codex exec … --output-last-message <报告> -`。
//!
//! - 行为由环境变量 `FAKE_CODEX_MODE` 决定：`report`（默认：把 `FAKE_CODEX_REPORT` 的内容写进报告，没有就写一份
//!   APPROVED）、`no-report`（正常退出但不写报告）、`fail`（退出码 3，不写报告）、`slow`（睡 120 秒）、
//!   `tmp`（先在 `%TEMP%` 根下建一个空的 `.tmpXXXXXX` 再写报告）、`late`（等 1.5 秒再写报告）、`report-fail`
//!   （写了报告却以退出码 3 结束）。
//! - 参数里没有 `--output-last-message` 时（当作 claude 评审方用）报告打到 stdout。
//! - `FAKE_CODEX_DUMP` 指向的文件里写下收到的参数、stdin、工作目录与环境变量名。

use std::io::Read;
use std::time::Duration;

use serde_json::json;

fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin);
    if let Some(dump) = std::env::var_os("FAKE_CODEX_DUMP") {
        let mut names: Vec<String> = std::env::vars_os()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        names.sort();
        let cwd = std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = std::fs::write(
            dump,
            json!({ "args": args, "stdin": stdin, "cwd": cwd, "env": names }).to_string(),
        );
    }
    let mode = std::env::var("FAKE_CODEX_MODE").unwrap_or_else(|_| "report".into());
    let report = value_after(&args, "--output-last-message");
    match mode.as_str() {
        "fail" => std::process::exit(3),
        "no-report" => {}
        "slow" => std::thread::sleep(Duration::from_secs(120)),
        _ => {
            if mode == "late" {
                std::thread::sleep(Duration::from_millis(1500));
            }
            if mode == "tmp" {
                let root = std::env::temp_dir();
                let stamp = std::process::id() % 1_000_000;
                let _ = std::fs::create_dir(root.join(format!(".tmp{stamp:06}")));
            }
            let text = std::env::var("FAKE_CODEX_REPORT")
                .unwrap_or_else(|_| "结论：APPROVED\n\n暂定总结论：没有问题。\n\n无发现\n".into());
            match report {
                Some(path) => {
                    let _ = std::fs::write(path, text);
                }
                // 当作 `claude -p --output-format text` 用时：最终回答就是 stdout。
                None => print!("{text}"),
            }
            if mode == "report-fail" {
                std::process::exit(3);
            }
        }
    }
}
