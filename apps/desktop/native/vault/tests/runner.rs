//! 运行器的操作系统部分（规格 §6.7 第 5～8 步、§6.11；ADR-020 §3.2、§3.4；WI-03）。只起本 crate 的 argv 打印器
//! （`atm-vault-test-child`）与 `cmd.exe` 运行测试自己写的 `.cmd`/`.bat`；文件都在构建目录下的 `vault-tests` 里。
//!
//! - 批处理（复核 P2-01 的矩阵）：`.cmd` 与 `.bat`；目录与文件名含空格、只有左括号、只有右括号、成对括号；零个、
//!   多个参数、覆盖裸参数字符集全部字符、末尾带反斜杠的裸参数。比较目标程序**实际收到的参数数组**、`%~f0` 与命令行
//!   字符串；改 `ComSpec` 不改变实际解释器。路径含 `%` `!` `^` `&` `,` `;` `=`（真实目录）时解析即拒。
//! - 创建即入 Job：丢掉 Job 句柄（宿主退出）后挂起中的子进程已结束；`JOB_LIST` 设置失败、`CreateProcessW` 失败按
//!   阶段报错。
//! - 第 8 步：退出码、超时、取消、孙进程握着输出管道、输出经遮罩器。
//! - 工作目录钉住：路径上有 junction 即拒。
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atm_vault::mask::Patterns;
use atm_vault::program::{self, Invalid, Lookup, Resolved};
use atm_vault::runner::{self, EnvBlock, Event, Fault, Launch, Limits, Stage, Waited};

const CHILD: &str = env!("CARGO_BIN_EXE_atm-vault-test-child");

fn root(name: &str) -> PathBuf {
    let dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("vault-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::path::absolute(dir).unwrap()
}

fn lookup(system_dir: &Path) -> Lookup<'_> {
    Lookup {
        path: None,
        pathext: None,
        system_dir,
    }
}

fn host_env() -> EnvBlock {
    let mut env = EnvBlock::default();
    for (k, v) in std::env::vars_os() {
        env.set(&k, &v);
    }
    env
}

struct Ran {
    waited: Waited,
    output: String,
    elapsed: Duration,
}

/// 起、恢复、监视到底（第 5、7、8 步）。
fn run(
    resolved: &Resolved,
    argv: &[String],
    env: &EnvBlock,
    cwd: &Path,
    limits: Limits,
    cancel_after: Option<Duration>,
    values: &[&[u8]],
) -> Ran {
    let line = program::command_line(resolved, argv, &[]);
    let application = PathBuf::from(resolved.interpreter.as_deref().unwrap_or(&resolved.program));
    let pinned = runner::pin(cwd, &[]).unwrap();
    let spawned = runner::spawn_suspended(&Launch {
        application: &application,
        command_line: &line,
        env,
        cwd: &pinned,
        fault: Fault::None,
    })
    .map_err(|e| e.error)
    .unwrap();
    spawned.resume().unwrap();
    let started = Instant::now();
    let out = Arc::new(Mutex::new(String::new()));
    let sink = {
        let out = out.clone();
        Arc::new(move |s: &str| out.lock().unwrap().push_str(s))
    };
    let cancel = Arc::new(Event::new().unwrap());
    if let Some(after) = cancel_after {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            cancel.set();
        });
    }
    let patterns = Patterns::build(values).unwrap();
    let waited = runner::supervise(spawned, &patterns, limits, &cancel, sink);
    let output = out.lock().unwrap().clone();
    Ran {
        waited,
        output,
        elapsed: started.elapsed(),
    }
}

fn limits() -> Limits {
    Limits {
        timeout: Duration::from_secs(60),
        grace: Duration::from_millis(500),
    }
}

fn child(mode: &str) -> (Resolved, EnvBlock) {
    let mut env = host_env();
    env.set("VAULT_TEST_CHILD".as_ref(), mode.as_ref());
    (
        Resolved {
            program: CHILD.to_owned(),
            interpreter: None,
        },
        env,
    )
}

// ---------------------------------------------------------------------------------------------------------------
// 批处理

/// 裸参数字符集的全部字符（§6.11）、末尾带反斜杠的、零个与多个参数。
fn arg_sets() -> Vec<Vec<String>> {
    vec![
        vec![],
        vec!["AZaz09_-.:/\\@+".into()],
        vec!["deploy".into(), "--prod".into(), "C:\\out\\".into()],
        vec![
            "a\\".into(),
            "b\\\\".into(),
            "@x".into(),
            "+y".into(),
            "k:v/w".into(),
        ],
    ]
}

#[test]
fn batch_scripts_with_spaces_and_parentheses_receive_exact_arguments() {
    let base = root("batch-accept");
    let system = runner::system_dir().unwrap();
    let dirs = [
        "with space",
        "paren(x)",
        "Program Files (x86)\\a b",
        "only(left",
        "only)right",
    ];
    let files = ["echoargs", "echo args", "left(", "right)", "pair(x)"];
    let mut cases = 0;
    for (i, dir) in dirs.iter().enumerate() {
        let dir = base.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (j, file) in files.iter().enumerate() {
            let ext = if (i + j) % 2 == 0 { "cmd" } else { "bat" };
            let script = dir.join(format!("{file}.{ext}"));
            std::fs::write(
                &script,
                format!("@echo off\r\necho %~f0\r\n\"{CHILD}\" %*\r\n"),
            )
            .unwrap();
            let resolved = program::resolve(script.to_str().unwrap(), &lookup(&system)).unwrap();
            assert_eq!(resolved.program, script.to_str().unwrap());
            assert_eq!(
                resolved.interpreter.as_deref(),
                Some(system.join("cmd.exe").to_str().unwrap())
            );
            for argv in arg_sets() {
                assert!(argv.iter().all(|a| program::bare_arg_ok(a)), "{argv:?}");
                let line = program::command_line(&resolved, &argv, &[]);
                let mut expected_line = format!("cmd.exe /d /s /c \"\"{}\"", resolved.program);
                for a in &argv {
                    expected_line.push(' ');
                    expected_line.push_str(a);
                }
                expected_line.push('"');
                assert_eq!(line, expected_line);
                let ran = run(&resolved, &argv, &host_env(), &base, limits(), None, &[]);
                assert_eq!(
                    ran.waited,
                    Waited::Exited(0),
                    "{script:?} {argv:?}: {}",
                    ran.output
                );
                let mut lines = ran.output.lines();
                assert_eq!(
                    lines.next(),
                    Some(resolved.program.as_str()),
                    "%~f0 of {script:?}"
                );
                let got: Vec<String> = serde_json::from_str(lines.next().unwrap()).unwrap();
                assert_eq!(got, argv, "{script:?}");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, dirs.len() * files.len() * arg_sets().len());
}

/// 改 `ComSpec` 不改变实际解释器：解释器是保存时的 `cmd.exe` 绝对路径，作为 `lpApplicationName` 传入。
#[test]
fn comspec_does_not_change_the_interpreter() {
    let base = root("batch-comspec");
    let system = runner::system_dir().unwrap();
    let script = base.join("x.cmd");
    std::fs::write(&script, "@echo off\r\necho interpreted-by-cmd\r\n").unwrap();
    let resolved = program::resolve(script.to_str().unwrap(), &lookup(&system)).unwrap();
    let mut env = host_env();
    env.set("ComSpec".as_ref(), CHILD.as_ref());
    let ran = run(&resolved, &[], &env, &base, limits(), None, &[]);
    assert_eq!(ran.output.trim(), "interpreted-by-cmd");
}

#[test]
fn batch_paths_with_forbidden_characters_are_refused_when_saved() {
    let base = root("batch-refuse");
    let system = runner::system_dir().unwrap();
    for dir in [
        "100%",
        "a!b",
        "a^b",
        "a&b",
        "a,b",
        "a;b",
        "a=b",
        "a) & calc (b",
    ] {
        let d = base.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("x.cmd");
        std::fs::write(&script, "@echo off\r\n").unwrap();
        assert_eq!(
            program::resolve(script.to_str().unwrap(), &lookup(&system)),
            Err(Invalid::BatchPath),
            "{dir}"
        );
    }
    // 文件名里同样不行。
    let script = base.join("a&b.bat");
    std::fs::write(&script, "@echo off\r\n").unwrap();
    assert_eq!(
        program::resolve(script.to_str().unwrap(), &lookup(&system)),
        Err(Invalid::BatchPath)
    );
    // 同样的字符在 .exe 的路径里不受批处理规则约束（直接启动按 CRT 规则引号化）。
    let exe = base.join("a&b").join("x.exe");
    std::fs::copy(CHILD, &exe).unwrap();
    assert!(program::resolve(exe.to_str().unwrap(), &lookup(&system)).is_ok());
}

/// 程序解析：PATH 与 PATHEXT、没有扩展名、扩展名不支持、文件不存在、8.3 短名的批处理。
#[test]
fn programs_resolve_by_path_and_extension() {
    let base = root("resolve");
    let system = runner::system_dir().unwrap();
    let bin = base.join("bin dir");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(CHILD, bin.join("tool.exe")).unwrap();
    std::fs::write(bin.join("tool.cmd"), "@echo off\r\n").unwrap();
    std::fs::write(bin.join("script.ps1"), "").unwrap();
    let path = std::env::join_paths([base.join("missing"), bin.clone()]).unwrap();
    fn look<'a>(path: &'a std::ffi::OsStr, pathext: &'a str, system: &'a Path) -> Lookup<'a> {
        Lookup {
            path: Some(path),
            pathext: Some(pathext.as_ref()),
            system_dir: system,
        }
    }
    let look = |pathext: &'static str| look(&path, pathext, &system);
    let r = program::resolve("tool", &look(".COM;.EXE;.BAT;.CMD")).unwrap();
    assert_eq!(r.program, bin.join("tool.exe").to_str().unwrap());
    assert_eq!(r.interpreter, None);
    let r = program::resolve("tool", &look(".CMD;.EXE")).unwrap();
    assert_eq!(r.program, bin.join("tool.cmd").to_str().unwrap());
    assert!(r.is_batch());
    assert_eq!(
        program::resolve("script.ps1", &look(".EXE")),
        Err(Invalid::UnsupportedExtension)
    );
    assert_eq!(
        program::resolve("nope", &look(".EXE")),
        Err(Invalid::InvalidProgram)
    );
    assert_eq!(
        program::resolve(base.join("nope.exe").to_str().unwrap(), &look(".EXE")),
        Err(Invalid::InvalidProgram)
    );
    // 尾随的点与空格：规范化后保存（GetFullPathNameW 去掉它们）。
    let trailing = format!("{}. ", bin.join("tool.cmd").to_str().unwrap());
    assert_eq!(
        program::resolve(&trailing, &look(".EXE")).unwrap().program,
        bin.join("tool.cmd").to_str().unwrap()
    );
}

// ---------------------------------------------------------------------------------------------------------------
// 创建即入 Job 与失败阶段

#[test]
fn closing_the_job_kills_a_suspended_child() {
    let base = root("job-close");
    let (resolved, env) = child("sleep:30000");
    let line = program::command_line(&resolved, &[], &[]);
    let pinned = runner::pin(&base, &[]).unwrap();
    let spawned = runner::spawn_suspended(&Launch {
        application: Path::new(&resolved.program),
        command_line: &line,
        env: &env,
        cwd: &pinned,
        fault: Fault::None,
    })
    .map_err(|e| e.error)
    .unwrap();
    assert!(
        spawned
            .process
            .birth()
            .is_some_and(|b| b.starts_with("win32:"))
    );
    let runner::Spawned { job, process, .. } = spawned;
    assert!(process.running());
    // 宿主被杀：Job 句柄关闭。子进程从没恢复过主线程，也必须已经结束。
    drop(job);
    let never = Event::new().unwrap();
    assert!(matches!(
        process.wait(Some(Duration::from_secs(10)), &never),
        Waited::Exited(_)
    ));
}

#[test]
fn spawn_failures_are_reported_by_stage_and_nothing_runs() {
    let base = root("spawn-fail");
    let (resolved, env) = child("sleep:30000");
    let line = program::command_line(&resolved, &[], &[]);
    let pinned = runner::pin(&base, &[]).unwrap();
    for (fault, stage) in [
        (Fault::JobList, Stage::Job),
        (Fault::CreateProcess, Stage::CreateProcess),
    ] {
        let r = runner::spawn_suspended(&Launch {
            application: Path::new(&resolved.program),
            command_line: &line,
            env: &env,
            cwd: &pinned,
            fault,
        });
        assert_eq!(r.err().map(|e| e.stage), Some(stage), "{fault:?}");
    }
}

// ---------------------------------------------------------------------------------------------------------------
// 第 8 步

#[test]
fn exit_codes_and_output_are_reported() {
    let base = root("exit");
    let (resolved, env) = child("exit:7");
    let ran = run(&resolved, &[], &env, &base, limits(), None, &[]);
    assert_eq!(ran.waited, Waited::Exited(7));
    assert_eq!(ran.output, "bye\n");
}

#[test]
fn a_timeout_ends_the_whole_job() {
    let base = root("timeout");
    let (resolved, env) = child("sleep:60000");
    let ran = run(
        &resolved,
        &[],
        &env,
        &base,
        Limits {
            timeout: Duration::from_millis(300),
            grace: Duration::from_millis(300),
        },
        None,
        &[],
    );
    assert_eq!(ran.waited, Waited::TimedOut);
    assert!(ran.elapsed < Duration::from_secs(10), "{:?}", ran.elapsed);
}

#[test]
fn cancel_ends_the_whole_job() {
    let base = root("cancel");
    let (resolved, env) = child("sleep:60000");
    let ran = run(
        &resolved,
        &[],
        &env,
        &base,
        limits(),
        Some(Duration::from_millis(300)),
        &[],
    );
    assert_eq!(ran.waited, Waited::Cancelled);
    assert!(ran.elapsed < Duration::from_secs(10), "{:?}", ran.elapsed);
}

/// 主进程退出后孙进程还握着输出管道：至多等 `grace`，然后结束整个 Job，读线程拿到 EOF。
#[test]
fn a_grandchild_holding_the_pipe_is_ended_after_the_grace() {
    let base = root("grandchild");
    let (resolved, env) = child("grandchild:60000");
    let grace = Duration::from_millis(300);
    let ran = run(
        &resolved,
        &[],
        &env,
        &base,
        Limits {
            timeout: Duration::from_secs(60),
            grace,
        },
        None,
        &[],
    );
    assert_eq!(ran.waited, Waited::Exited(0));
    // 宽限期一到就结束 Job，读线程立刻拿到 EOF（不靠「读线程卡住」之后的取消，那要再等 2 秒）。
    assert!(ran.elapsed >= grace, "{:?}", ran.elapsed);
    assert!(
        ran.elapsed < Duration::from_millis(1800),
        "{:?}",
        ran.elapsed
    );
    let pid: u32 = ran
        .output
        .trim()
        .strip_prefix("grandchild=")
        .unwrap()
        .parse()
        .unwrap();
    assert!(!alive(pid), "the grandchild outlived the run");
}

/// 这个 PID 的进程还活着（打不开算已结束）。
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: 只取同步权限；句柄用完即关。
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return false;
    }
    // SAFETY: 句柄有效。等一会儿：Job 结束是异步的。
    let r = unsafe { WaitForSingleObject(h, 2000) };
    unsafe { CloseHandle(h) };
    r == WAIT_TIMEOUT
}

#[test]
fn output_passes_through_the_masker_before_the_sink() {
    let base = root("mask");
    let (resolved, env) = child("print:token=tok_live_0123456789 done");
    let ran = run(
        &resolved,
        &[],
        &env,
        &base,
        limits(),
        None,
        &[b"tok_live_0123456789"],
    );
    assert_eq!(ran.output, "token=[REDACTED] done");
}

#[test]
fn the_environment_block_is_case_insensitive_and_carries_secrets() {
    let base = root("env");
    let (resolved, mut env) = child("env:DEPLOY_TOKEN");
    env.set("deploy_token".as_ref(), "from-host".as_ref());
    env.set_secret("DEPLOY_TOKEN", "tok-from-vault");
    assert!(env.contains("Deploy_Token"));
    let ran = run(&resolved, &[], &env, &base, limits(), None, &[]);
    assert_eq!(ran.output.trim(), "tok-from-vault");
}

// ---------------------------------------------------------------------------------------------------------------
// 工作目录钉住

#[test]
fn a_junction_on_the_working_directory_path_is_refused() {
    let base = root("pin");
    std::fs::create_dir_all(base.join("real").join("sub")).unwrap();
    let status = std::process::Command::new(runner::system_dir().unwrap().join("cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .arg(base.join("link"))
        .arg(base.join("real"))
        .output()
        .unwrap();
    assert!(status.status.success(), "mklink /J");
    assert!(runner::pin(&base, &["real", "sub"]).is_ok());
    assert!(runner::pin(&base, &["link", "sub"]).is_err());
    assert!(runner::pin(&base.join("link"), &["sub"]).is_err());
    assert!(runner::pin(&base, &["missing"]).is_err());
    // 钉住期间不能改名。
    let pinned = runner::pin(&base, &["real"]).unwrap();
    assert!(std::fs::rename(base.join("real"), base.join("moved")).is_err());
    drop(pinned);
    std::fs::rename(base.join("real"), base.join("moved")).unwrap();
}

/// 规格 §6.11 验收：机器上有 `C:\Program Files\nodejs\pnpm.cmd` 时，按批处理授权跑一次 `pnpm --version`
/// （路径带空格，只读版本号）。没有就跳过。
#[test]
fn pnpm_under_program_files_runs_when_present() {
    let pnpm = Path::new(r"C:\Program Files\nodejs\pnpm.cmd");
    if !pnpm.is_file() {
        return;
    }
    let base = root("pnpm");
    let system = runner::system_dir().unwrap();
    let resolved = program::resolve(pnpm.to_str().unwrap(), &lookup(&system)).unwrap();
    assert!(resolved.is_batch());
    let argv = vec!["--version".to_owned()];
    let ran = run(&resolved, &argv, &host_env(), &base, limits(), None, &[]);
    assert_eq!(ran.waited, Waited::Exited(0), "{}", ran.output);
    let version = ran.output.trim();
    assert!(
        version.split('.').count() == 3 && version.split('.').all(|p| p.parse::<u32>().is_ok()),
        "{version}"
    );
}

/// 特殊路径的支持边界（批处理复核 P2-02，`program` 模块文档的表）：扩展路径前缀、备用数据流拒绝
/// （`INVALID_PROGRAM`）；批处理的 8.3 短名拒绝（`BATCH_PATH`，保存值要能与 `%~f0` 逐字比较），`.exe` 的短名照存。
#[test]
fn special_program_paths_follow_the_documented_boundary() {
    use std::os::windows::ffi::OsStrExt;
    let base = root("special");
    let system = runner::system_dir().unwrap();
    let dir = base.join("long directory name");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("script.cmd");
    std::fs::write(&script, "@echo off\r\n").unwrap();
    std::fs::copy(CHILD, dir.join("tool.exe")).unwrap();
    let s = script.to_str().unwrap();
    assert_eq!(
        program::resolve(&format!(r"\\?\{s}"), &lookup(&system)),
        Err(Invalid::InvalidProgram)
    );
    std::fs::write(format!("{s}:alt"), "@echo off\r\n").unwrap();
    assert_eq!(
        program::resolve(&format!("{s}:alt"), &lookup(&system)),
        Err(Invalid::InvalidProgram)
    );
    // 8.3 短名：卷上关掉了短名时 GetShortPathNameW 原样返回，这一段不适用。
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: 输入以 0 结尾，缓冲大小如实给出。
    let n = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
            wide.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    let short = String::from_utf16(&buf[..n]).unwrap();
    if n > 0 && short != dir.to_str().unwrap() {
        let short_script = format!(r"{short}\script.cmd");
        assert_eq!(
            program::resolve(&short_script, &lookup(&system)),
            Err(Invalid::BatchPath)
        );
        let short_exe = format!(r"{short}\tool.exe");
        assert_eq!(
            program::resolve(&short_exe, &lookup(&system))
                .unwrap()
                .program,
            short_exe
        );
    }
}
