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
/// 库原样不动。
#[test]
fn a_publication_killed_before_published_is_written_is_finished() {
    for authority_written in [false, true] {
        let layout = Layout::new(dir(&format!("finish-{authority_written}")));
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
            cv::decide(&layout),
            Startup::FinishPublishing {
                generation: G.into()
            }
        );
        cv::finish_publishing(&layout, G, T).unwrap();
        let ManifestState::Present(m) = cv::read_manifest(&layout) else {
            panic!("no manifest");
        };
        assert_eq!(cv::decide(&layout), Startup::Published(m));
        assert!(
            matches!(cv::read_authority(&layout), AuthorityState::Present(a)
                    if a.authority == "v3" && a.generation.as_deref() == Some(G))
        );
        assert_eq!(std::fs::read(layout.database()).unwrap(), database);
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

/// 只有 `source_root` 明写着 null 的才是没做完的全新安装，丢弃重做。3.5.0 及更早转换到一半的（记着来源）、来源缺了或
/// 读不懂的，按全新安装另起一代：那份暂存留着。
#[test]
fn an_attempt_with_another_source_is_not_thrown_away() {
    let layout = Layout::new(dir("other-source"));
    cv::fresh_install(&layout, G, T).unwrap();
    std::fs::remove_dir_all(layout.data()).unwrap();
    std::fs::create_dir_all(layout.staging(G)).unwrap();
    let manifest = |source: &str| {
        let text = format!(r#"{{"generation":"{G}","phase":"IMPORT"{source}}}"#);
        std::fs::write(layout.manifest(), text).unwrap();
        cv::decide(&layout)
    };
    assert_eq!(
        manifest(r#","source_root":null"#),
        Startup::Restart {
            generation: G.into()
        }
    );
    for source in [r#","source_root":"C:/old""#, r#","source_root":7"#, ""] {
        assert_eq!(manifest(source), Startup::FreshInstall, "{source}");
    }
}
