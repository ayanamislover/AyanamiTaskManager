//! 真实的 atm-mcp 桥：从工作树构建它，经 stdio 与它说 MCP。`atm-runtime` 的用例也编译这个文件。
#![allow(dead_code)]

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub fn shim_crate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("mcp-shim")
}

pub fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// 从工作树构建桥与唤醒替身（mcp-shim 是独立 crate、独立 lock）。构建失败是硬失败，不跳过。
pub fn shim() -> &'static (PathBuf, PathBuf) {
    static BUILT: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    BUILT.get_or_init(|| {
        let dir = shim_crate();
        let status = Command::new("cargo")
            .args(["build", "--locked", "--bins", "--examples"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
            .status()
            .expect("cargo");
        assert!(status.success(), "building atm-mcp failed");
        let debug = dir.join("target").join("debug");
        let exe = debug.join(program("atm-mcp"));
        let wake = debug.join("examples").join(program("wake-recorder"));
        assert!(exe.is_file() && wake.is_file());
        (exe, wake)
    })
}

/// Agent 替身（`mcp-shim/examples/agent-standin.rs`）：它拉起桥，桥认它做客户端。杀掉一个、再起一个，
/// 就是「Agent 崩溃后重启」——新替身是另一个进程，旧会话的客户端已经退出。
pub fn standin() -> PathBuf {
    shim();
    let exe = shim_crate()
        .join("target")
        .join("debug")
        .join("examples")
        .join(program("agent-standin"));
    assert!(exe.is_file());
    exe
}

pub struct Bridge {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: i64,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Bridge {
    pub fn spawn(cmd: Command) -> Bridge {
        let mut cmd = cmd;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().expect("spawn atm-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Bridge {
            child,
            stdin,
            lines,
            next_id: 0,
        }
    }

    pub fn request(&mut self, method: &str, params: Value, wait: Duration) -> Value {
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let reply = self.lines.recv_timeout(wait).expect("bridge reply");
        serde_json::from_str(&reply).unwrap()
    }

    pub fn initialize(&mut self, client: &str) -> Value {
        self.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": client, "version": "1"}}),
            Duration::from_secs(60),
        )
    }

    /// 一次工具调用的结果（成功或工具级错误都有 result）。协议层的错误没有 result，这里直接失败，
    /// 免得调用方把 null 当成功（R1-P2-01）；要测协议错误的用例用 `request`。
    pub fn call(&mut self, tool: &str, args: Value) -> Value {
        let reply = self.request(
            "tools/call",
            json!({"name": tool, "arguments": args}),
            Duration::from_secs(60),
        );
        assert!(
            reply["result"].is_object(),
            "{tool}：没有工具结果（协议层错误）：{reply}"
        );
        reply["result"].clone()
    }
}
