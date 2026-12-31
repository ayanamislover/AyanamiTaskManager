//! 发布中断之后的续做：用全新安装造发布物，在每个落盘点停下，再照宿主的判定走完。

use atm_store::publication::{self as cv, AuthorityState, Layout, ManifestState, Startup};
use std::path::{Path, PathBuf};

const T: &str = "2026-12-01T00:00:00.000Z";
const G: &str = "01K0000000000000000000PUBL";

fn dir(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"));
    let d = target.join("store-tests").join("publication").join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// 发布物改名之后、写完 PUBLISHED 之前被杀：`A` 还没写、或已经写了。下次启动认出发布物就是这一代，补写完成；
/// 库原样不动。旁边有没有 2.x 的旧根都一样。
#[test]
fn a_publication_killed_before_published_is_written_is_finished() {
    for authority_written in [false, true] {
        for legacy in [false, true] {
            let layout = Layout::new(dir(&format!("finish-{authority_written}-{legacy}")));
            let done = cv::fresh_install(&layout, G, T).unwrap();
            if !authority_written {
                std::fs::remove_file(layout.authority()).unwrap();
            }
            cv::write_manifest(
                &layout,
                &cv::Manifest {
                    phase: cv::Phase::Publishing,
                    published_at: None,
                    ..done
                },
            )
            .unwrap();
            let database = std::fs::read(layout.database()).unwrap();
            assert_eq!(
                cv::decide(&layout, legacy),
                Startup::FinishPublishing {
                    generation: G.into()
                }
            );
            cv::finish_publishing(&layout, G, T).unwrap();
            let ManifestState::Present(m) = cv::read_manifest(&layout) else {
                panic!("no manifest");
            };
            assert_eq!(cv::decide(&layout, legacy), Startup::Published(m));
            assert!(
                matches!(cv::read_authority(&layout), AuthorityState::Present(a)
                    if a.authority == "v3" && a.generation.as_deref() == Some(G))
            );
            assert_eq!(std::fs::read(layout.database()).unwrap(), database);
        }
    }
}

/// 回退到之前的 3.x 时它们要读得懂：全新安装写出的清单与 3.10.2 逐字节相同，权威记录只少一项它们允许没有的
/// `accepted_source_digest`。
#[test]
fn both_files_are_written_the_way_earlier_versions_read_them() {
    let layout = Layout::new(dir("same-files"));
    cv::fresh_install(&layout, G, T).unwrap();
    assert_eq!(
        std::fs::read_to_string(layout.manifest()).unwrap(),
        format!(
            r#"{{"accepted_unconvertible":[],"business_digest":{{}},"converter_version":"atm-store-legacy/1","failure":null,"generation":"{G}","phase":"PUBLISHED","publication_digest":"0b46ac3f7cce7f0d06d1652dd5b766af33e6cc7f7b0c10e2e2ec84134db9dd6f","published_at":"{T}","schema":1,"source_files":[],"source_root":null,"started_at":"{T}","verify_digest":null}}"#
        )
    );
    assert_eq!(
        std::fs::read_to_string(layout.authority()).unwrap(),
        format!(r#"{{"at":"{T}","authority":"v3","by":"publish","generation":"{G}","txn":null}}"#)
    );
}

/// 从 2.x 转换来的数据根：清单里只有之前的版本才认的字段，按库重写时原样留着；它自己缺的补上。
#[test]
fn what_a_conversion_recorded_survives_a_rewrite() {
    let layout = Layout::new(dir("converted"));
    cv::fresh_install(&layout, G, T).unwrap();
    let converted = r#"{"schema":1,"converter_version":"atm-store-legacy/1","source_root":"C:/old","source_files":[{"mtime":1790000000000,"rel":"registry/registry.sqlite","sha256":"ab","size":4096}],"business_digest":{"P1":"cd"},"accepted_unconvertible":["P2"],"generation":"OTHER","phase":"FAILED","verify_digest":"ef","publication_digest":null,"started_at":"2026-10-20T00:00:00.000Z","published_at":null,"failure":"disk full"}"#;
    std::fs::write(layout.manifest(), converted).unwrap();
    cv::finish_publishing(&layout, G, T).unwrap();
    let mut want: serde_json::Value = serde_json::from_str(converted).unwrap();
    for (k, v) in [
        ("generation", G),
        ("phase", "PUBLISHED"),
        ("published_at", T),
        (
            "publication_digest",
            "0b46ac3f7cce7f0d06d1652dd5b766af33e6cc7f7b0c10e2e2ec84134db9dd6f",
        ),
    ] {
        want[k] = v.into();
    }
    want["failure"] = serde_json::Value::Null;
    let got: serde_json::Value =
        serde_json::from_slice(&std::fs::read(layout.manifest()).unwrap()).unwrap();
    assert_eq!(got, want);
}

/// `source_root` 缺了或不是字符串：不当成没做完的全新安装，暂存里的半成品不丢。
#[test]
fn an_attempt_whose_source_is_unknown_is_not_thrown_away() {
    let layout = Layout::new(dir("no-source"));
    cv::fresh_install(&layout, G, T).unwrap();
    std::fs::remove_dir_all(layout.data()).unwrap();
    std::fs::create_dir_all(layout.staging(G)).unwrap();
    for (source, restart) in [("null", true), ("7", false), ("", false)] {
        let source = match source {
            "" => String::new(),
            v => format!(r#","source_root":{v}"#),
        };
        let manifest = format!(r#"{{"generation":"{G}","phase":"IMPORT"{source}}}"#);
        std::fs::write(layout.manifest(), manifest).unwrap();
        let startup = cv::decide(&layout, false);
        assert_eq!(
            matches!(startup, Startup::Restart { .. }),
            restart,
            "{source}: {startup:?}"
        );
    }
}

/// 2.x 没有 Mac 版：Finder 打开过旧根、留下 `.DS_Store`，不等于有 2.x 的数据。
#[test]
#[cfg(not(windows))]
fn a_root_finder_has_opened_is_not_2x_data() {
    let d = dir("finder");
    let legacy = d.join("L");
    std::fs::create_dir_all(&legacy).unwrap();
    for name in ["ATM_AGENT_GUIDE.md", ".DS_Store"] {
        std::fs::write(legacy.join(name), "x").unwrap();
    }
    let present = cv::legacy_present(&legacy).unwrap();
    assert_eq!(
        cv::decide(&Layout::new(d.join("N")), present),
        Startup::FreshInstall
    );
}
