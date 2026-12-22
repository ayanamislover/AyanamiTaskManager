//! 后台任务的失败要有人看得到（ATM-T-1322）。
//!
//! 正式版的宿主是 `windows_subsystem = "windows"`，没有 stderr：写到那里等于没写。库里一律走
//! `atm_domain::diag::emit`（宿主接到 `host.log`）；`runtime/src/main.rs` 是带控制台的开发程序，不在此列。

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 往标准输出或标准错误写的那些行。
fn prints(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .filter(|line| {
            ["eprint!(", "eprintln!(", "print!(", "println!("]
                .iter()
                .any(|m| line.contains(m))
        })
        .collect()
}

#[test]
fn background_failures_go_to_the_host_log_not_to_a_missing_stderr() {
    assert_eq!(
        prints("  eprintln!(\"x\");\n// eprintln!(\"y\")\nemit(1);"),
        ["eprintln!(\"x\");"]
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    sources(&root.join("../jobs/src"), &mut files);
    assert!(files.len() > 8, "scanned only {}", files.len());
    let console = root.join("src").join("main.rs");
    for file in files.iter().filter(|file| **file != console) {
        let text = std::fs::read_to_string(file).unwrap();
        assert_eq!(prints(&text), Vec::<&str>::new(), "{}", file.display());
    }
}
