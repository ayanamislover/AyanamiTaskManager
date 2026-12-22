//! 启动器不能把调用方的管道交给常驻宿主：Agent 的脚本经 `cmd`、`atm.exe` 等叫醒 ATM 并捕获输出时，
//! 管道句柄会一路漏进启动器，宿主再握着它，调用方就永远等不到 EOF。`--cli` 一路靠继承标准流，输出要照样回来。
//!
//! 启动器按安装根的样子拷出去、作为独立进程运行，假宿主是本程序的另一份拷贝。所以不用 libtest：它不认识
//! `--background`，会当场退出。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use atm_install_state::procs;

/// 有这个环境变量就是假宿主，值是它写自己 PID 的文件。
const FAKE_HOST: &str = "ATM_TEST_FAKE_HOST_PID_FILE";
const HOST_LIVES: Duration = Duration::from_secs(20);
const EOF_WITHIN: Duration = Duration::from_secs(5);

fn main() {
    if let Some(pid_file) = std::env::var_os(FAKE_HOST) {
        fake_host(Path::new(&pid_file));
        return;
    }
    a_background_start_gives_the_callers_pipe_back();
    println!("a_background_start_gives_the_callers_pipe_back ... ok");
    a_cli_run_still_answers_on_the_callers_pipe();
    println!("a_cli_run_still_answers_on_the_callers_pipe ... ok");
}

fn fake_host(pid_file: &Path) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--cli") {
        println!("fake host got {args:?}");
        return;
    }
    std::fs::write(pid_file, format!("{}.", std::process::id())).unwrap();
    std::thread::sleep(HOST_LIVES);
}

/// 一个合成的安装根；丢弃时先结束假宿主（它占着自己的 exe），再删目录。
struct Install(PathBuf);

impl Install {
    fn new(name: &str) -> Install {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("launcher-handles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let version = dir.join("install").join("app-3.0.0");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(
            dir.join("install").join("app.json"),
            r#"{"current":"3.0.0"}"#,
        )
        .unwrap();
        std::fs::copy(
            env!("CARGO_BIN_EXE_atm-launcher"),
            dir.join("install").join("AyanamiTaskManager.exe"),
        )
        .unwrap();
        // 真宿主是窗口程序。控制台程序由没有控制台的启动器拉起时会弹出一个黑窗口，所以把拷贝的子系统改成窗口。
        let mut exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let pe = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
        exe[pe + 0x5c] = 2; // IMAGE_SUBSYSTEM_WINDOWS_GUI
        std::fs::write(version.join("AyanamiTaskManager.exe"), exe).unwrap();
        Install(dir)
    }

    fn launcher(&self) -> PathBuf {
        self.0.join("install").join("AyanamiTaskManager.exe")
    }

    fn with_env<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env(FAKE_HOST, self.0.join("host.pid"))
            .env("APPDATA", self.0.join("appdata"))
            .env("LOCALAPPDATA", self.0.join("local"))
            .env("ATM3_DATA_DIR", self.0.join("v3-data"))
            .env("ATM_DATA_DIR", self.0.join("data"))
            .env_remove("ELECTRON_RUN_AS_NODE")
    }

    /// 假宿主写下的 PID；末尾的点说明写完了。
    fn host_pid(&self) -> Option<u32> {
        let text = std::fs::read_to_string(self.0.join("host.pid")).ok()?;
        text.strip_suffix('.')?.parse().ok()
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        if let Some(host) = self.host_pid().and_then(procs::find) {
            procs::terminate(&host.identity());
            procs::wait_all_gone(&[host.identity()], Duration::from_secs(5));
        }
        // 刚退出的程序，它的 exe 还会被占住一小会儿。
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn a_background_start_gives_the_callers_pipe_back() {
    let install = Install::new("background");
    // cmd 把自己的输出换成 nul 再起启动器，原来的管道留在它手里、可继承：启动器的标准句柄是 nul，管道作为
    // 一个没有名字的句柄漏进来。atm.exe 用 `Stdio::null()` 叫醒 ATM 时也是这样。
    let mut child = install
        .with_env(
            Command::new("cmd.exe")
                .args(["/d", "/c"])
                .arg(install.launcher())
                .args(["--background", ">nul"]),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tell, eof) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = stdout.read_to_end(&mut Vec::new());
        let _ = tell.send(());
    });

    // 从宿主跑起来那一刻算：之前的耗时是建进程与杀毒扫描，和这里要查的事无关。
    let deadline = Instant::now() + Duration::from_secs(60);
    let host = loop {
        if let Some(pid) = install.host_pid() {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "the launcher never started the host"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        eof.recv_timeout(EOF_WITHIN).is_ok(),
        "no EOF {EOF_WITHIN:?} after the host started: it holds the caller's pipe"
    );
    assert!(
        procs::find(host).is_some(),
        "the host was gone, so the EOF proves nothing"
    );
    assert!(child.wait().unwrap().success());
}

fn a_cli_run_still_answers_on_the_callers_pipe() {
    let install = Install::new("cli");
    let output = install
        .with_env(Command::new(install.launcher()).args(["--cli", "status"]))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        r#"fake host got ["--cli", "status"]"#
    );
}
