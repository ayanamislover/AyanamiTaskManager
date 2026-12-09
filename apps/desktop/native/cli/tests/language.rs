//! atm.exe 的界面语言（ADR-018 第 2、6 节）：给人看的帮助与错误按 `ATM_LANG` → 偏好文件 → 系统语言；
//! 给 Agent 与脚本解析的 `--json` 输出与退出码在两种语言下逐字节相同。

mod support;

use atm_locale::{Lang, has_cjk};
use std::process::Command;
use support::*;

fn en(root: &std::path::Path, args: &[&str]) -> Run {
    atm_with(root, args, &[("ATM_LANG", "en")])
}

/// 同一条命令在中文与英文下各跑一次，stdout 与退出码必须逐字节相同（`--json` 的机器输出）。
fn same_bytes(root: &std::path::Path, args: &[&str]) -> Run {
    let zh = atm_in(root, args);
    let en = en(root, args);
    assert_eq!(zh.code, en.code, "{args:?}: exit codes differ");
    assert_eq!(
        zh.stdout, en.stdout,
        "{args:?}: JSON differs between languages"
    );
    assert!(!zh.stdout.trim().is_empty(), "{args:?}: no JSON");
    zh
}

#[test]
fn json_output_is_byte_identical_in_both_languages() {
    let root = bare_root("cli-lang-json");
    // 本地拒绝、用法错误、不认识的命令、服务不可用（附离线检查）、离线检查本身、recover 的用法错误。
    let refused = same_bytes(&root, &["--json", "project", "archive", "ATM"]);
    assert_eq!(refused.code, 3);
    assert!(refused.stdout.contains("该操作只能由用户在 ATM 桌面端操作"));
    let usage = same_bytes(&root, &["--json", "task", "patch", "ATM-T-1"]);
    assert_eq!(usage.code, 2);
    assert!(
        usage.stdout.contains("缺少必填选项 --version"),
        "{}",
        usage.stdout
    );
    assert!(usage.stdout.contains("<任务键>"), "{}", usage.stdout);
    assert_eq!(same_bytes(&root, &["--json", "frobnicate"]).code, 2);
    let unavailable = same_bytes(&root, &["--json", "status"]);
    assert_eq!(unavailable.code, 4);
    assert!(unavailable.stdout.contains("ATM_RUNTIME_UNAVAILABLE"));
    same_bytes(&root, &["--json", "doctor", "--offline"]);
    assert_eq!(same_bytes(&root, &["--json", "recover"]).code, 2);
    // 应答经真实服务回来的错误信封（NOT_FOUND 一类）：服务端 message 本来就是中文，CLI 不改它。
    let w = world("cli-lang-json-online");
    let zh = w.atm(&["--json", "task", "show", "ATM-T-9999"]);
    let en = atm_with(
        &w.root,
        &["--json", "task", "show", "ATM-T-9999"],
        &[("ATM_LANG", "en")],
    );
    assert_eq!((zh.code, &zh.stdout), (en.code, &en.stdout));
    assert_eq!(zh.code, 1, "{}{}", zh.stdout, zh.stderr);
}

#[test]
fn human_output_follows_the_language() {
    let root = bare_root("cli-lang-human");
    let help = en(&root, &["--help"]);
    assert_eq!(help.code, 0);
    assert!(!has_cjk(help.stdout.as_bytes()), "{}", help.stdout);
    assert!(
        help.stdout
            .contains("project archive / restore, backup create / restore, export, import"),
        "{}",
        help.stdout
    );
    // 本地拒绝：英文句子 + 英文入口。
    let refused = en(&root, &["backup", "create"]);
    assert_eq!(refused.code, 3);
    assert_eq!(
        refused.stderr,
        "Only the user can do this, in the ATM desktop app: ATM window > project page > Data tools > Back up now\n"
    );
    // 用法错误。
    let usage = en(&root, &["task", "patch", "ATM-T-1"]);
    assert_eq!(usage.code, 2);
    assert_eq!(
        usage.stderr,
        "Usage error: Missing required option --version\nUsage: atm task patch <task-key> --version <version> --operation <operation> [--reason <reason>] [--title <title>]\nFull help: atm --help\n"
    );
    let missing = en(&root, &["brief"]);
    assert!(
        missing
            .stderr
            .starts_with("Usage error: Missing argument <project>\n"),
        "{}",
        missing.stderr
    );
    // 服务不可用：码照旧，句子是英文；附带的离线检查也是英文。
    let unavailable = en(&root, &["status"]);
    assert_eq!(unavailable.code, 4);
    assert!(
        unavailable
            .stderr
            .starts_with("ATM_RUNTIME_UNAVAILABLE: The AyanamiTaskManager service isn't running"),
        "{}",
        unavailable.stderr
    );
    let doctor = en(&root, &["doctor", "--offline"]);
    assert!(!has_cjk(doctor.stdout.as_bytes()), "{}", doctor.stdout);
    // 同样的命令在中文下照旧。
    let zh = atm_in(&root, &["task", "patch", "ATM-T-1"]);
    assert!(
        zh.stderr.starts_with("用法错误：缺少必填选项 --version\n"),
        "{}",
        zh.stderr
    );
}

/// 英文下转述服务端错误：码与英文的提示行，服务端 message 原样（3.3.0 的已知限制）。
#[test]
fn server_errors_keep_their_code_and_message_in_english() {
    let w = world("cli-lang-server-error");
    let human = atm_with(
        &w.root,
        &["task", "show", "ATM-T-9999"],
        &[("ATM_LANG", "en")],
    );
    assert_eq!(human.code, 1, "{}{}", human.stdout, human.stderr);
    let json = w.atm(&["--json", "task", "show", "ATM-T-9999"]).json();
    let code = json["error"]["code"].as_str().unwrap();
    let message = json["error"]["message"].as_str().unwrap();
    assert!(
        human.stderr.starts_with(&format!("{code}: {message}\n")),
        "{}",
        human.stderr
    );
}

/// 偏好文件里的选择生效；`ATM_LANG` 优先于它。
#[test]
fn the_preference_file_is_read_and_the_environment_wins() {
    let root = bare_root("cli-lang-preference");
    std::fs::write(
        root.join(atm_locale::PREFERENCES_FILE),
        r#"{"language":"en"}"#,
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_atm"));
    command
        .arg("--help")
        .env("ATM3_DATA_DIR", &root)
        .env("LOCALAPPDATA", root.join("localappdata"))
        .env_remove("ATM_LANG");
    let output = command.output().unwrap();
    assert!(
        !has_cjk(&output.stdout),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let pinned = atm_in(&root, &["--help"]);
    assert!(pinned.stdout.contains("用法："), "{}", pinned.stdout);
}

/// 不设 `ATM_LANG`、没有偏好文件：输出语言与这台机器的系统显示语言一致（与 runner 的语言无关）。
#[test]
fn without_atm_lang_the_help_follows_the_system_language() {
    let root = bare_root("cli-lang-system");
    let output = Command::new(env!("CARGO_BIN_EXE_atm"))
        .arg("--help")
        .env("ATM3_DATA_DIR", &root)
        .env("LOCALAPPDATA", root.join("localappdata"))
        .env_remove("ATM_LANG")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let expected = Lang::for_system_tag(atm_locale::system_language().as_deref());
    assert_eq!(
        has_cjk(&output.stdout),
        expected == Lang::ZhCn,
        "system language {:?}: {}",
        atm_locale::system_language(),
        String::from_utf8_lossy(&output.stdout)
    );
}
