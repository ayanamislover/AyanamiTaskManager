//! `atm secret run` 的执行部分（规格 §13）：注入、遮罩、字节原样、退出码、进程树收尾。
#![cfg(windows)]

use atm_vault::inject::{run_to, variable_ok};
use atm_vault::secret::SecretText;
use std::ffi::OsString;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn go(argv: &[&str], vars: &[(&str, &str)]) -> (io::Result<i32>, Vec<u8>, Vec<u8>) {
    let (out, err) = (Sink::default(), Sink::default());
    let argv: Vec<OsString> = argv.iter().map(OsString::from).collect();
    let vars: Vec<(String, SecretText)> = vars
        .iter()
        .map(|(k, v)| ((*k).to_owned(), SecretText::copy_from(v)))
        .collect();
    let r = run_to(&argv, &vars, out.clone(), err.clone()).map(|done| {
        assert!(done.lost.is_none(), "{:?}", done.lost);
        done.code
    });
    let take = |s: Sink| s.0.lock().unwrap().clone();
    (r, take(out), take(err))
}

const PS: &str = "powershell.exe";

fn ps(script: &str, vars: &[(&str, &str)]) -> (io::Result<i32>, Vec<u8>, Vec<u8>) {
    go(
        &[PS, "-NoProfile", "-NonInteractive", "-Command", script],
        vars,
    )
}

#[test]
fn the_command_gets_the_value_and_its_output_is_masked() {
    let secret = "tok_Inject-0123456789/+x";
    let (code, out, err) = ps(
        "$b=[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($env:INJECTED_KEY));\
         [Console]::Out.Write(\"len=$($env:INJECTED_KEY.Length) raw=$env:INJECTED_KEY b64=$b end\");\
         [Console]::Error.Write(\"err=$env:INJECTED_KEY\"); exit 7",
        &[("INJECTED_KEY", secret)],
    );
    let (out, err) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    );
    assert_eq!(code.unwrap(), 7, "{err}");
    assert!(
        out.starts_with(&format!("len={} raw=[REDACTED] b64=", secret.len())),
        "{out}"
    );
    assert!(out.ends_with(" end"), "{out}");
    assert!(!out.contains("Inject") && !out.contains("aW5qZWN0") && !err.contains(secret));
    assert_eq!(err, "err=[REDACTED]");
    // 只给这条命令：本进程的环境没有变。
    assert!(std::env::var_os("INJECTED_KEY").is_none());
}

/// 常用语言默认会打出来的写法也遮：Python `quote` 保留 `/`，JS `encodeURIComponent` 保留 `!'()*`，JSON 转义引号与反斜杠。
#[test]
fn the_usual_spellings_of_a_value_are_masked_too() {
    let secret = r#"p/q+r!s"t\u=0123"#;
    let script = r#"[Console]::Out.Write('p/q%2Br%21s%22t%5Cu%3D0123 p%2Fq%2Br!s%22t%5Cu%3D0123 p/q+r!s\"t\\u=0123 p/q+r ok')"#;
    let (code, out, err) = ps(script, &[("K", secret)]);
    assert_eq!(code.unwrap(), 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "[REDACTED] [REDACTED] [REDACTED] p/q+r ok"
    );
}

/// 一段输出里有没有露出值的任何 16 字节（折行、缩进先去掉，拼起来看）。
fn exposes(output: &[u8], secret: &str) -> bool {
    let joined: Vec<u8> = output
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    secret
        .as_bytes()
        .windows(16)
        .any(|piece| joined.windows(16).any(|w| w == piece))
}

/// Windows PowerShell 5.1 的报错按终端宽度折行，把长值切成几段：以前整个值就这样进了对话（SEC-1，ATM-T-1323）。
#[test]
fn a_long_value_folded_over_several_lines_is_masked_in_every_piece() {
    // 每一段都不一样，免得靠重复的内容蒙混过关。
    let secret: String = (0..113u32)
        .map(|i| {
            char::from(
                b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"
                    [(i * i * 7 + i * 13) as usize % 57],
            )
        })
        .collect();
    assert_eq!(secret.len(), 113);
    for script in [
        "Write-Error (('x' * 40) + $env:K)",
        "throw $env:K",
        "[Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($env:K), 'InsertLineBreaks')",
    ] {
        let (_, out, err) = ps(script, &[("K", &secret)]);
        assert!(
            !out.is_empty() || !err.is_empty(),
            "{script} printed nothing"
        );
        for stream in [&out, &err] {
            assert!(
                !exposes(stream, &secret),
                "{script}: {}",
                String::from_utf8_lossy(stream)
            );
        }
        // base64 折行后也拼不回去（`enc` 的第一项是从头对齐的标准写法）。
        let encoded = String::from_utf8(atm_vault::enc::enc(secret.as_bytes()).remove(0)).unwrap();
        assert!(!exposes(&out, &encoded), "{script}");
    }
    // 只有整条的值才遮：与值有相同开头、相同片段的输出一个字节也不改。
    let plain = format!("{}-{}", &secret[..60], &secret[70..]).repeat(3);
    let (_, out, _) = ps(
        &format!("[Console]::Out.Write('{plain}')"),
        &[("K", &secret)],
    );
    assert_eq!(String::from_utf8(out).unwrap(), plain);
}

/// JSON 里的控制字符转义（评审 r1 R1-4）：每一行都短于遮罩下限的多行值也一样。
#[test]
fn json_escapes_of_control_characters_are_masked() {
    for secret in ["abc\tdef", "ab\r\ncd\nef\u{1}", "a\"b\t\\c\"d"] {
        let (code, out, err) = ps(
            "[Console]::Out.Write('<' + (ConvertTo-Json $env:K -Compress) + '>')",
            &[("K", secret)],
        );
        assert_eq!(code.unwrap(), 0, "{}", String::from_utf8_lossy(&err));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<\"[REDACTED]\">",
            "{secret:?}"
        );
    }
}

/// 非 ASCII 的值（评审 r2）：Python 默认的 JSON 转义（含代理对）与本机代码页的字节也遮；旁边的普通中文不动。
#[test]
fn non_ascii_values_are_masked_in_json_escapes_and_the_local_code_page() {
    let secret = "密钥-中文😀";
    let (code, out, err) = ps(
        r"[Console]::Out.Write('<\u5bc6\u94a5-\u4e2d\u6587\ud83d\ude00>')",
        &[("K", secret)],
    );
    assert_eq!(code.unwrap(), 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(String::from_utf8(out).unwrap(), "<[REDACTED]>");

    let (code, out, err) = ps(
        "$a=[Text.Encoding]::Default; $b=$a.GetBytes('[' + $env:K + ']');\
         $o=[Console]::OpenStandardOutput(); $o.Write($b,0,$b.Length); $o.Flush()",
        &[("K", "caf\u{e9}-value-\u{e9}")],
    );
    assert_eq!(code.unwrap(), 0, "{}", String::from_utf8_lossy(&err));
    assert_eq!(String::from_utf8(out).unwrap(), "[[REDACTED]]");

    // 代码页表示不了的字不拿 `?` 去匹配：普通输出里的 `??` 不动（评审 r3）。
    let (code, out, _) = ps(
        "[Console]::Out.Write('???? ?? new-file.ts')",
        &[("K", "😀😀")],
    );
    assert_eq!(code.unwrap(), 0);
    assert_eq!(String::from_utf8(out).unwrap(), "???? ?? new-file.ts");
}

/// 输出写不出去（磁盘满）：命令照常跑完，报告输出不完整；读的人先走了（断管）不算。
#[test]
fn a_failed_write_is_reported_and_a_closed_reader_is_not() {
    struct Full(usize, io::ErrorKind);
    impl Write for Full {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(self.1.into());
            }
            let n = b.len().min(self.0);
            self.0 -= n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let argv: Vec<OsString> = [PS, "-NoProfile", "-Command", "'x' * 300000; exit 4"]
        .iter()
        .map(OsString::from)
        .collect();
    for (kind, reported) in [
        (io::ErrorKind::StorageFull, true),
        (io::ErrorKind::BrokenPipe, false),
    ] {
        let done = run_to(&argv, &[], Full(1000, kind), Sink::default()).unwrap();
        assert_eq!(done.code, 4);
        assert_eq!(done.lost.map(|e| e.kind()), reported.then_some(kind));
    }
}

#[test]
fn other_bytes_pass_through_untouched_and_short_values_are_not_masked() {
    // GBK 的「中文」、裸 CR、NUL、一行很长的输出：都不解码、不按行切。
    let (code, out, _) = ps(
        "$o=[Console]::OpenStandardOutput(); $a=[byte[]](0xD6,0xD0,0xCE,0xC4,13,0,0xFF);\
         $o.Write($a,0,7); $l=[byte[]]::new(200000); for($i=0;$i -lt 200000;$i++){$l[$i]=49};\
         $o.Write($l,0,200000); $o.Flush()",
        &[("SHORT", "1")],
    );
    assert_eq!(code.unwrap(), 0);
    assert_eq!(out.len(), 200_007);
    assert_eq!(out[..7], [0xD6, 0xD0, 0xCE, 0xC4, 13, 0, 0xFF]);
    assert!(out[7..].iter().all(|b| *b == b'1'));
}

#[test]
fn batch_files_on_path_start_by_bare_name_and_a_missing_program_is_an_error() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("inject-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("hello tool.cmd"),
        "@echo arg=%1 key=%BATCH_KEY%\r\n@exit /b 3\r\n",
    )
    .unwrap();
    let path = dir.join("hello tool");
    let (code, out, _) = go(
        &[path.to_str().unwrap(), "a b"],
        &[("BATCH_KEY", "batch-secret-value")],
    );
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(code.unwrap(), 3);
    assert_eq!(
        String::from_utf8_lossy(&out).trim_end(),
        "arg=\"a b\" key=[REDACTED]"
    );
    assert!(go(&["no-such-program-atm"], &[]).0.is_err());
}

/// 主进程退出后，仍占着输出的后代不会让命令一直挂着，也不会带着密钥留下来。
#[test]
fn a_descendant_holding_the_output_ends_with_the_command() {
    let started = Instant::now();
    let (code, out, _) = ps(
        "$p=Start-Process powershell.exe -NoNewWindow -PassThru -ArgumentList \
         '-NoProfile','-Command','Start-Sleep 120'; [Console]::Out.Write($p.Id); exit 0",
        &[("K", "descendant-secret")],
    );
    assert_eq!(code.unwrap(), 0);
    assert!(started.elapsed() < Duration::from_secs(60));
    let pid = String::from_utf8(out).unwrap();
    let alive = std::process::Command::new("tasklist.exe")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&alive.stdout).into_owned();
    assert!(
        !listed.contains(&format!("\"{pid}\"")),
        "still running: {listed}"
    );
}

#[test]
fn reserved_and_malformed_variable_names_are_refused() {
    assert!(variable_ok("OPENAI_API_KEY") && variable_ok("_x1"));
    for bad in ["", "1A", "a.b", "a-b", "Path", "TEMP", "A=B", "A B"] {
        assert!(!variable_ok(bad), "{bad:?}");
    }
}
