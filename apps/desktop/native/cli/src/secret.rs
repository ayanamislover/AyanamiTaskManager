//! `atm secret list` / `atm secret run`（ATM-D-805；规格 docs/secrets-vault.md §13）：Agent 在自己的终端里带着密钥跑命令。
//!
//! 项目由当前目录认（同 begin），或用 `--project` 写明；用户在设置里授权过这个项目才给。值只进那条命令的环境变量，
//! 不打印；命令输出里出现的值替换成 `[REDACTED]`。`run` 成功起了命令时，退出码就是命令的退出码。

use crate::{FAILED, Failure, OK, Out, call, discover, fail, i18n, show, unavailable, with_query};
use atm_vault::inject;
use atm_vault::secret::SecretText;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::Write;

/// 命令没起来（与 shell 的「找不到命令」同一个数）。
const NOT_STARTED: i32 = 127;

pub struct Request {
    project: Option<String>,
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
        _ => return Err(i18n::needs_subcommand("secret")),
    };
    let mut r = Request {
        project: None,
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

pub fn run(out: Out, request: Request) -> i32 {
    let target = match discover::discover() {
        Ok(target) => target,
        Err(why) => return unavailable(out, &why, false),
    };
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|d| d.to_str().map(str::to_owned));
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
    if let Some(project) = &request.project {
        body["project"] = json!(project);
    }
    if let Some(cwd) = &cwd {
        body["cwd"] = json!(cwd);
    }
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
}
