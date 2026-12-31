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
