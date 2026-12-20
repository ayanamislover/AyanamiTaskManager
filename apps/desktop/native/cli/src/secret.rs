//! `atm secret list` / `run` / `set` / `group`（ATM-D-805、ATM-D-807、ATM-D-810；规格 docs/secrets-vault.md §13）：Agent 在自己的终端里带着密钥
//! 跑命令，或者自己存密钥。
//!
//! 项目由当前目录认（同 begin），或用 `--project` 写明；用户在设置里授权过这个项目才给。值只进那条命令的环境变量，
//! 不打印；命令输出里出现的值替换成 `[REDACTED]`。`run` 成功起了命令时，退出码就是命令的退出码。
//!
//! `set` 的值来自文件、环境变量或标准输入，不收写在命令行里的值（会留在命令记录与对话里），也不回显看不懂的参数。

use crate::{FAILED, Failure, OK, Out, call, discover, fail, i18n, show, unavailable, with_query};
use atm_vault::inject;
use atm_vault::intake::{self, Form, Refusal};
use atm_vault::secret::SecretText;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

/// 命令没起来（与 shell 的「找不到命令」同一个数）。
const NOT_STARTED: i32 = 127;

/// 值从哪里来。
#[derive(Debug, PartialEq)]
enum Source {
    Stdin,
    /// 文件；`key` 是 `.env` / `.properties` 里的键。
    File {
        path: PathBuf,
        key: Option<String>,
    },
    Variable(String),
}

#[derive(Debug, PartialEq)]
struct Set {
    name: String,
    source: Source,
    base64: bool,
    replace: bool,
    group: Option<String>,
}

pub struct Request {
    project: Option<String>,
    set: Option<Set>,
    /// `group`：（分组，条目名）。
    group: Option<(String, Vec<String>)>,
    /// （环境变量名，条目名）。
    vars: Vec<(String, String)>,
    /// `run` 的命令；`list` 为空。
    command: Vec<String>,
}

/// `args` 是 `secret` 之后的部分。出错给说明文字。
pub fn parse(args: &[String]) -> Result<Request, String> {
    let (list, rest) = match args.split_first().map(|(s, r)| (s.as_str(), r)) {
        Some(("list", rest)) => (true, rest),
        Some(("run", rest)) => (false, rest),
        Some(("set", rest)) => return parse_set(rest),
        Some(("group", rest)) => return parse_group(rest),
        _ => return Err(i18n::needs_subcommand("secret")),
    };
    let mut r = Request {
        project: None,
        set: None,
        group: None,
        vars: Vec::new(),
        command: Vec::new(),
    };
    let mut i = 0;
    while i < rest.len() {
        let (name, inline) = match rest[i].split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (rest[i].as_str(), None),
        };
        i += 1;
        let mut value = || match inline.clone() {
            Some(v) => Ok(v),
            None => {
                i += 1;
                rest.get(i - 1)
                    .cloned()
                    .ok_or_else(|| i18n::missing_value(name.trim_start_matches('-')))
            }
        };
        match name {
            "--project" => r.project = Some(value()?),
            "-e" | "--env" if !list => {
                let given = value()?;
                let (var, item) = given.split_once('=').unwrap_or((&given, &given));
                if !inject::variable_ok(var) {
                    return Err(i18n::bad_variable(var));
                }
                if r.vars.iter().any(|(v, _)| v.eq_ignore_ascii_case(var)) {
                    return Err(i18n::given_twice(var));
                }
                r.vars.push((var.to_owned(), item.to_owned()));
            }
            "--" if !list => {
                r.command = rest[i..].to_vec();
                break;
            }
            other if other.starts_with('-') => {
                return Err(i18n::unknown_option(other.trim_start_matches('-')));
            }
            other => return Err(i18n::extra_argument(other)),
        }
    }
    if !list && (r.vars.is_empty() || r.command.is_empty()) {
        return Err(i18n::SECRET_RUN_NEEDS.get().to_owned());
    }
    Ok(r)
}

/// `group <分组> <名字>…`；分组写 `""` 是移出分组。
fn parse_group(args: &[String]) -> Result<Request, String> {
    let (mut project, mut words) = (None, Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if let Some(code) = arg.strip_prefix("--project=") {
            project = Some(code.to_owned());
        } else if arg == "--project" {
            let code = rest.next().ok_or_else(|| i18n::missing_value("project"))?;
            project = Some(code.clone());
        } else if arg.starts_with('-') {
            return Err(i18n::unknown_option(arg.trim_start_matches('-')));
        } else {
            words.push(arg.clone());
        }
    }
    if words.len() < 2 {
        return Err(i18n::SECRET_GROUP_NEEDS.get().to_owned());
    }
    let group = words.remove(0);
    Ok(Request {
        project,
        set: None,
        group: Some((group, words)),
        vars: Vec::new(),
        command: Vec::new(),
    })
}

/// `set` 的参数。看不懂的参数不回显：可能正是写错位置的值。
fn parse_set(args: &[String]) -> Result<Request, String> {
    let (mut project, mut name, mut file, mut key, mut variable) = (None, None, None, None, None);
    let mut group = None;
    let (mut base64, mut replace) = (false, false);
    let mut i = 0;
    while i < args.len() {
        let (option, inline) = match args[i].split_once('=') {
            Some((option, value)) if option.starts_with("--") => (option, Some(value.to_owned())),
            _ => (args[i].as_str(), None),
        };
        i += 1;
        let slot = match option {
            "--project" => &mut project,
            "--from-file" => &mut file,
            "--key" => &mut key,
            "--from-env" => &mut variable,
            "--group" => &mut group,
            "--base64" | "--replace" if inline.is_none() => {
                if option == "--base64" {
                    base64 = true;
                } else {
                    replace = true;
                }
                continue;
            }
            text if !text.starts_with('-') && name.is_none() => {
                if !name_ok(text) {
                    return Err(i18n::SECRET_NAME_RULE.get().to_owned());
                }
                name = Some(text.to_owned());
                continue;
            }
            _ => return Err(i18n::SECRET_SET_UNEXPECTED.get().to_owned()),
        };
        if slot.is_some() {
            return Err(i18n::given_twice(option.trim_start_matches('-')));
        }
        let given = inline.or_else(|| {
            i += 1;
            args.get(i - 1).cloned()
        });
        *slot = Some(given.ok_or_else(|| i18n::missing_value(option.trim_start_matches('-')))?);
    }
    let name = name.ok_or_else(|| i18n::SECRET_NAME_RULE.get().to_owned())?;
    let source = match (file, key, variable) {
        (Some(path), key, None) => Source::File {
            path: PathBuf::from(path),
            key,
        },
        (None, None, Some(variable)) => Source::Variable(variable),
        (None, None, None) => Source::Stdin,
        _ => return Err(i18n::SECRET_ONE_SOURCE.get().to_owned()),
    };
    if base64 && !matches!(source, Source::Stdin | Source::File { key: None, .. }) {
        return Err(i18n::SECRET_ONE_SOURCE.get().to_owned());
    }
    Ok(Request {
        project,
        set: Some(Set {
            name,
            source,
            base64,
            replace,
            group,
        }),
        group: None,
        vars: Vec::new(),
        command: Vec::new(),
    })
}

/// 同服务的 `valid_name`：先在本地拒绝，免得把写错位置的值发出去。
fn name_ok(name: &str) -> bool {
    (1..=atm_vault::limits::NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// 读出要存的值。错误文字里没有内容。
fn read_value(set: &Set) -> Result<SecretText, String> {
    let how = match &set.source {
        Source::File { key: Some(key), .. } => Form::Entry(key),
        _ if set.base64 => Form::Base64,
        _ => Form::Whole,
    };
    let (taken, from) = match &set.source {
        Source::Variable(name) => {
            let value = std::env::var(name)
                .map(SecretText::new)
                .map_err(|_| i18n::secret_no_variable(name))?;
            (intake::text(&value), name.clone())
        }
        Source::File { path, .. } => {
            let from = path.display().to_string();
            let file = std::fs::File::open(path)
                .map_err(|e| i18n::file_unreadable(&from, &e.to_string()))?;
            (intake::read(file, how), from)
        }
        Source::Stdin => {
            let stdin = std::io::stdin();
            if stdin.is_terminal() {
                return Err(i18n::SECRET_ONE_SOURCE.get().to_owned());
            }
            (intake::read(stdin.lock(), how), "-".to_owned())
        }
    };
    taken.map_err(|e| match e {
        Refusal::Io(e) => i18n::file_unreadable(&from, &e.to_string()),
        Refusal::TooLarge => i18n::SECRET_TOO_LARGE.get().to_owned(),
        Refusal::NotText => i18n::SECRET_NOT_TEXT.get().to_owned(),
        Refusal::Unclosed(key) => i18n::secret_unclosed(&key),
        Refusal::NoEntry(key) => i18n::secret_no_key(&key),
    })
}

/// `atm secret set`：读出值、发给服务。输出只有名字。
fn store(out: Out, set: Set, project: Option<String>) -> i32 {
    let refuse = |message: String| {
        if out.json {
            println!(
                "{}",
                json!({"error": {"code": "SECRET_SOURCE", "message": message}})
            );
        } else {
            eprintln!("{message}");
        }
        FAILED
    };
    let value = match read_value(&set) {
        Ok(value) if value.is_empty() => return refuse(i18n::SECRET_EMPTY.get().to_owned()),
        Ok(value) => value,
        Err(message) => return refuse(message),
    };
    let target = match discover::discover() {
        Ok(target) => target,
        Err(why) => return unavailable(out, &why, false),
    };
    let mut body = json!({
        "name": set.name,
        "value": intake::to_json(value),
        "replace": set.replace,
        "agent_id": crate::AGENT_ID,
    });
    if let Some(group) = &set.group {
        body["group"] = json!(group);
    }
    locate(&mut body, project.as_deref(), current_dir().as_deref());
    let answer = call(&target, "POST", "/api/v1/secrets", Some(&body));
    atm_vault::plain::scrub_json(&mut body);
    match answer {
        Ok(answer) if out.json => {
            println!("{answer}");
            OK
        }
        Ok(answer) => {
            println!(
                "{}",
                i18n::secret_saved(&set.name, answer["replaced"] == true)
            );
            OK
        }
        Err(failure) => fail(out, failure),
    }
}

/// 请求里写明项目与当前目录。
fn locate(body: &mut Value, project: Option<&str>, cwd: Option<&str>) {
    for (key, value) in [("project", project), ("cwd", cwd)] {
        if let Some(value) = value {
            body[key] = json!(value);
        }
    }
}

fn current_dir() -> Option<String> {
    std::env::current_dir()
        .ok()
        .and_then(|d| d.to_str().map(str::to_owned))
}

pub fn run(out: Out, request: Request) -> i32 {
    if let Some(set) = request.set {
        return store(out, set, request.project);
    }
    let target = match discover::discover() {
        Ok(target) => target,
        Err(why) => return unavailable(out, &why, false),
    };
    let cwd = current_dir();
    if let Some((group, names)) = &request.group {
        let mut body = json!({ "group": group, "names": names, "agent_id": crate::AGENT_ID });
        locate(&mut body, request.project.as_deref(), cwd.as_deref());
        return match call(&target, "PUT", "/api/v1/secrets/group", Some(&body)) {
            Ok(value) => {
                show(out, &value, &[("moved", None)]);
                OK
            }
            Err(failure) => fail(out, failure),
        };
    }
    if request.command.is_empty() {
        let path = with_query(
            "/api/v1/secrets",
            &[("project", request.project), ("cwd", cwd)],
        );
        return match call(&target, "GET", &path, None) {
            Ok(value) => {
                show(out, &value, &[("names", None)]);
                OK
            }
            Err(failure) => fail(out, failure),
        };
    }
    let names: Vec<&str> = request.vars.iter().map(|(_, item)| item.as_str()).collect();
    let mut body = json!({ "names": names, "agent_id": crate::AGENT_ID });
    locate(&mut body, request.project.as_deref(), cwd.as_deref());
    let mut answer = match call(&target, "POST", "/api/v1/secrets/use", Some(&body)) {
        Ok(value) => value,
        Err(failure) => return fail(out, failure),
    };
    let mut vars = Vec::with_capacity(request.vars.len());
    for (var, item) in &request.vars {
        let Some(Value::String(value)) = answer["values"].get(item) else {
            atm_vault::plain::scrub_json(&mut answer);
            return fail(out, Failure::Response);
        };
        vars.push((var.clone(), SecretText::copy_from(value)));
    }
    atm_vault::plain::scrub_json(&mut answer);
    let argv: Vec<OsString> = request.command.iter().map(OsString::from).collect();
    match inject::run(&argv, &vars) {
        Ok(done) => match done.lost {
            None => done.code,
            Some(e) => {
                // 写不出去的可能正是 stderr：`eprintln!` 这时会崩溃，把命令的退出码也丢了。
                let _ = writeln!(std::io::stderr(), "{}", i18n::output_lost(&e.to_string()));
                if done.code == 0 { FAILED } else { done.code }
            }
        },
        Err(e) => {
            let message = i18n::command_failed(&request.command[0], &e.to_string());
            if out.json {
                println!(
                    "{}",
                    json!({"error": {"code": "COMMAND_NOT_STARTED", "message": message}})
                );
            } else {
                eprintln!("{message}");
            }
            NOT_STARTED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Request, String> {
        parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn variables_default_to_the_item_name_and_the_command_is_taken_as_is() {
        let r = p(&[
            "run",
            "-e",
            "A_KEY",
            "--env=B=b.key",
            "--project",
            "ATM",
            "--",
            "x",
            "-e",
            "--json",
        ])
        .ok()
        .unwrap();
        assert_eq!(
            r.vars,
            [
                ("A_KEY".into(), "A_KEY".into()),
                ("B".into(), "b.key".into())
            ]
        );
        assert_eq!(r.project.as_deref(), Some("ATM"));
        assert_eq!(r.command, ["x", "-e", "--json"]);
        assert!(p(&["list"]).is_ok());
    }

    #[test]
    fn bad_requests_are_refused_before_anything_is_sent() {
        for bad in [
            &[][..],
            &["show"],
            &["run", "--", "x"],
            &["run", "-e", "A"],
            &["run", "-e", "A", "--"],
            &["run", "-e", "A", "x"],
            &["run", "-e", "path", "--", "x"],
            &["run", "-e", "b.key", "--", "x"],
            &["run", "-e", "A", "-e", "a=B", "--", "x"],
            &["run", "-e"],
            &["list", "-e", "A"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn group_takes_a_group_and_names() {
        let r = p(&["group", "服务器 SSH", "A", "--project", "ATM", "B"])
            .ok()
            .unwrap();
        assert_eq!(r.project.as_deref(), Some("ATM"));
        assert_eq!(
            r.group,
            Some(("服务器 SSH".into(), vec!["A".into(), "B".into()]))
        );
        assert_eq!(p(&["group", "", "A"]).ok().unwrap().group.unwrap().0, "");
        for bad in [
            &["group"][..],
            &["group", "G"],
            &["group", "G", "A", "--project"],
            &["group", "G", "A", "--x"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
        let set = p(&["set", "A", "--group", "G"]).ok().unwrap().set.unwrap();
        assert_eq!(set.group.as_deref(), Some("G"));
    }

    #[test]
    fn set_takes_one_source_and_never_echoes_a_misplaced_value() {
        let set = |args: &[&str]| p(args).ok().unwrap().set.unwrap();
        assert_eq!(set(&["set", "A"]).source, Source::Stdin);
        let s = set(&["set", "--replace", "A", "--from-file=.env", "--key", "B"]);
        assert!(s.replace && s.name == "A");
        assert_eq!(
            s.source,
            Source::File {
                path: ".env".into(),
                key: Some("B".into())
            }
        );
        assert_eq!(
            set(&["set", "A", "--from-env", "B"]).source,
            Source::Variable("B".into())
        );
        for bad in [
            &["set"][..],
            &["set", "A", "s3cret"],
            &["set", "A=s3cret"],
            &["set", "A", "--value=s3cret"],
            &["set", "A", "-s3cret"],
            &["set", "A", "--replace=s3cret"],
            &["set", "A", "--from-file", "x", "--from-env", "B"],
            &["set", "A", "--from-file", "x", "--from-file", "s3cret"],
            &["set", "A", "--key", "B"],
            &["set", "A", "--from-env", "B", "--base64"],
            &["set", "A", "--from-file"],
        ] {
            let message = p(bad).err().unwrap();
            assert!(!message.contains("s3cret"), "{bad:?} {message}");
        }
    }
}
