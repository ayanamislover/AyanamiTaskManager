//! 运行器验收用的无害小程序（`tests/runner.rs`；规格 §6.11 批处理验收的「argv 打印器」）。不进发布包。
//!
//! 默认把收到的参数（不含程序名）按 JSON 字符串数组写到 stdout 一行。环境变量 `VAULT_TEST_CHILD` 选别的动作：
//!
//! - `env:<名>`：打印这个环境变量的值（没有就打印 `<unset>`）；
//! - `sleep:<毫秒>`：睡这么久再退出；
//! - `grandchild:<毫秒>`：起一个睡这么久的自己（继承 stdout），打印它的 PID，自己立刻退出；
//! - `exit:<码>`：打印 `bye` 后以这个退出码退出；
//! - `print:<文本>`：原样打印文本（不加换行）。

use std::io::Write;
use std::time::Duration;

fn main() {
    let mode = std::env::var("VAULT_TEST_CHILD").unwrap_or_default();
    let (kind, arg) = mode.split_once(':').unwrap_or((mode.as_str(), ""));
    let mut out = std::io::stdout();
    match kind {
        "env" => {
            let v = std::env::var(arg).unwrap_or_else(|_| "<unset>".into());
            let _ = writeln!(out, "{v}");
        }
        "sleep" => std::thread::sleep(Duration::from_millis(arg.parse().unwrap_or(0))),
        // 孙进程故意不等：它要在本进程退出之后继续握着继承来的 stdout。
        #[allow(clippy::zombie_processes)]
        "grandchild" => {
            let exe = std::env::current_exe().expect("current exe");
            let grandchild = std::process::Command::new(exe)
                .env("VAULT_TEST_CHILD", format!("sleep:{arg}"))
                .spawn()
                .expect("spawn the grandchild");
            let _ = writeln!(out, "grandchild={}", grandchild.id());
        }
        "exit" => {
            let _ = writeln!(out, "bye");
            let _ = out.flush();
            std::process::exit(arg.parse().unwrap_or(0));
        }
        "print" => {
            let _ = write!(out, "{arg}");
        }
        _ => {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let _ = writeln!(
                out,
                "{}",
                serde_json::to_string(&args).expect("strings serialize")
            );
        }
    }
    let _ = out.flush();
}
