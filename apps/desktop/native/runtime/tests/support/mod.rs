//! 运行时用例的共用夹具：2.x 数据根的样子、选项、事件记录。
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atm_runtime::{Event, Options};
use atm_store::publication::Quiesce;

pub const T: &str = "2026-10-01T00:00:00.000Z";

/// 测试的可写目录：跟着 `CARGO_TARGET_DIR` 走（W2 r1 P2-02）。
pub fn test_root() -> PathBuf {
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("target")
        })
        .join("runtime-tests");
    // 相对的 CARGO_TARGET_DIR 是相对于调用方的工作目录；子进程与 SQLite 的 URI 都要绝对路径。
    std::path::absolute(root).unwrap()
}

pub fn dir(name: &str) -> PathBuf {
    let d = test_root().join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 2.x 的数据根：这个版本只看它在不在，不读内容。返回 `L`。
pub fn legacy_root(base: &Path) -> PathBuf {
    let root = base.join("L");
    for (file, bytes) in [
        ("registry/registry.sqlite", &b"registry"[..]),
        ("projects/P1/project.sqlite", b"project"),
        ("sync/config.json", b"{}"),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    root
}

/// 一棵目录里每个文件的相对路径、修改时间与内容：前后相等就是一个字节也没动。
pub fn tree(root: &Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push((
                    e.path().strip_prefix(root).unwrap().to_path_buf(),
                    e.metadata().unwrap().modified().unwrap(),
                    std::fs::read(e.path()).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

#[derive(Clone, Default)]
pub struct Events(Arc<Mutex<Vec<Event>>>);

impl Events {
    pub fn observer(&self) -> Arc<dyn Fn(Event) + Send + Sync> {
        let me = self.0.clone();
        Arc::new(move |e| me.lock().unwrap().push(e))
    }
    pub fn take(&self) -> Vec<Event> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
    pub fn seen(&self) -> Vec<Event> {
        self.0.lock().unwrap().clone()
    }
}

pub fn options(n: &Path, legacy: &Path, events: &Events) -> Options {
    Options {
        n: n.to_path_buf(),
        legacy: legacy.to_path_buf(),
        version: "3.0.0-test".into(),
        handoff: None,
        quiesce: Box::new(|| Quiesce::Quiet),
        sweep_every: Duration::from_secs(3600),
        observe: events.observer(),
        notify: None,
        maintenance: false,
        metrics_capture: false,
        mobile: None,
        desk: None,
        may_open: None,
    }
}

/// `N\runtime` 里的文件名（排序）。
pub fn runtime_files(n: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(n.join("runtime"))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// 原始 HTTP GET（不带令牌）：返回 (状态码, body)。连不上返回 `None`。
pub fn get(port: u16, path: &str) -> Option<(u16, String)> {
    get_with(port, path, "")
}

/// 带 daemon.json 里的令牌（只在用例进程的内存里）。
pub fn get_authorized(port: u16, path: &str, token: &str) -> Option<(u16, String)> {
    get_with(port, path, &format!("Authorization: Bearer {token}\r\n"))
}

fn get_with(port: u16, path: &str, headers: &str) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )
    .ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Connection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).ok()?;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split(' ').nth(1)?.parse().ok()?;
    Some((
        status,
        text.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned(),
    ))
}
