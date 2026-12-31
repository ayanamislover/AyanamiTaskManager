//! 首次升级提示的资格（ADR-018 第 2 节「升级的老用户」）与真实的启动流程拼在一起验收。
//!
//! 宿主的做法照搬到这里：启动 runtime 之前 `atm_locale::first_run(n, || cv::had_data(..))`，第一次进入
//! `Serving` 之后 `atm_locale::settle_notice(n, resolved)`。生效语言固定成「系统、英文」，
//! 不读机器的显示语言。
//!
//! 每个新装中断用例都按顺序断言三件事：先断言恢复后真的进入了 `Serving`；再断言偏好文件里的 `hadData` 仍为假；
//! 最后才断言记录为 `none`。
//! 「发布未完成（`PUBLISHING`、尚未改名）」这一个中断点依赖 `Restart` 的前置修复（ATM-T-1239），由 T-1235 验收。

mod support;

use atm_locale::{
    FirstRun, Lang, LanguageNotice, Preference, PrefsRead, Resolved, Source, first_run, read_prefs,
    settle_notice,
};
use atm_store::publication::{self as cv, Layout, ManifestState};
use support::*;

const SYSTEM_EN: Resolved = Resolved {
    preference: Preference::System,
    lang: Lang::En,
    source: Source::System,
};

/// 宿主的第一步：没有偏好文件时，在启动 runtime 之前写下 `hadData`。
fn host_first_run(n: &std::path::Path) -> FirstRun {
    first_run(n, || cv::had_data(&Layout::new(n))).unwrap()
}

/// 启动一次，必须进入 `Serving`。
fn boot_to_serving(n: &std::path::Path) {
    drop(atm_runtime::start(&options(n, &Events::default())).expect("the boot fails"));
}

fn had_data(n: &std::path::Path) -> Option<bool> {
    match read_prefs(n) {
        PrefsRead::Present(p) => p.had_data(),
        other => panic!("{other:?}"),
    }
}

/// 新装英文系统，第一步写盘前被打断：上一次只留下了运行时目录（宿主记录、日志），`N` 里没有数据。
#[test]
fn a_fresh_install_interrupted_before_the_first_write_is_not_prompted() {
    let d = dir("lang-fresh-before-write");
    let n = d.join("N");
    std::fs::create_dir_all(n.join("runtime").join("logs")).unwrap();
    std::fs::write(n.join("runtime").join("host.json"), "{}").unwrap();
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    // 一：真的进入了 Serving。
    boot_to_serving(&n);
    // 二：`hadData` 仍是第一步记下的假。
    assert_eq!(had_data(&n), Some(false));
    // 三：记录为 none。
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// 新装英文系统，发布完成但尚未进入 `Serving` 时被打断：下次启动走 `Published`，`hadData` 已在第一步固定。
#[test]
fn a_fresh_install_interrupted_after_publishing_is_not_prompted() {
    let d = dir("lang-fresh-after-publish");
    let n = d.join("N");
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    // 上一次启动做完了 S1 的发布，在开放入口之前退出（没有进入 Serving，第二步没有执行）。
    cv::fresh_install(&Layout::new(&n), "g-fresh", T).unwrap();
    assert!(
        cv::had_data(&Layout::new(&n)),
        "the publication is there now"
    );
    // 再次启动：偏好文件已经有了，第一步不改它。
    assert_eq!(host_first_run(&n), FirstRun::Existing);
    boot_to_serving(&n);
    assert_eq!(had_data(&n), Some(false));
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// 新装英文系统，发布未完成时被打断（ADR-018 r4 P2-02，前置修复 ATM-T-1239）：上一次启动的 S1 写下了
/// `PUBLISHING` 的清单、建好的空库还在 staging，没来得及改名发布。下次启动判定为 `Restart`，丢弃后重新建库。
#[test]
fn a_fresh_install_interrupted_while_publishing_is_not_prompted() {
    let d = dir("lang-fresh-publishing");
    let n = d.join("N");
    let layout = Layout::new(&n);
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    // 照 `fresh_install` 的步骤留下它在写清单与改名之间的样子：清单停在 PUBLISHING，发布物与 `A` 都还没有。
    let interrupted = "01J000000000000000000GEN02";
    let done = cv::fresh_install(&layout, interrupted, T).unwrap();
    std::fs::create_dir_all(layout.staging(interrupted)).unwrap();
    std::fs::rename(layout.data(), layout.staging(interrupted).join("data")).unwrap();
    std::fs::remove_file(layout.authority()).unwrap();
    cv::write_manifest(
        &layout,
        &cv::Manifest {
            phase: cv::Phase::Publishing,
            published_at: None,
            ..done
        },
    )
    .unwrap();
    assert_eq!(
        cv::decide(&layout),
        cv::Startup::Restart {
            generation: interrupted.into()
        }
    );
    // 再次启动：偏好文件已经有了，第一步不改它（这时 `N` 里有清单与 staging，重新判定会得出「有过数据」）。
    assert_eq!(host_first_run(&n), FirstRun::Existing);
    // 一：真的进入了 Serving，而且是重新发布的一代。
    boot_to_serving(&n);
    let m = match cv::read_manifest(&layout) {
        ManifestState::Present(m) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(m.phase, cv::Phase::Published);
    assert_ne!(m.generation, interrupted, "the attempt is discarded");
    // 二：`hadData` 仍是第一步记下的假。
    assert_eq!(had_data(&n), Some(false));
    // 三：记录为 none。
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// r4 P2-01：已有 3.x 发布物、清单缺失或损坏、没有偏好文件的英文系统。照常服务原来的库（ATM-T-1378），
/// 资格靠第一步记下的 `hadData` 认出来。
#[test]
fn a_publication_without_a_good_manifest_is_served_and_still_prompted() {
    for case in ["missing", "corrupt"] {
        let d = dir(&format!("lang-manifest-{case}"));
        let n = d.join("N");
        let layout = Layout::new(&n);
        cv::fresh_install(&layout, "g-used", T).unwrap();
        match case {
            "missing" => std::fs::remove_file(layout.manifest()).unwrap(),
            _ => std::fs::write(layout.manifest(), "{ torn").unwrap(),
        }
        assert_eq!(host_first_run(&n), FirstRun::Written { had_data: true });
        // 一：真的进入了 Serving，服务的是原来那一代。
        boot_to_serving(&n);
        assert!(
            matches!(cv::read_manifest(&layout), ManifestState::Present(m) if m.generation == "g-used"),
            "{case}"
        );
        assert!(!n.join("quarantine").exists(), "{case}");
        // 二：hadData 仍是第一步记下的真；资格为 pending。
        assert_eq!(had_data(&n), Some(true), "{case}");
        assert_eq!(
            settle_notice(&n, SYSTEM_EN).unwrap(),
            Some(LanguageNotice::Pending),
            "{case}"
        );
    }
}

/// 已有 3.x 数据（正常发布过）的英文系统：提示；处理之前每次启动都还是 pending。
#[test]
fn an_existing_3x_install_is_prompted_until_handled() {
    let d = dir("lang-existing");
    let n = d.join("N");
    // 3.3 之前的版本已经建过库：没有偏好文件。
    boot_to_serving(&n);
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: true });
    boot_to_serving(&n);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::Pending)
    );
    boot_to_serving(&n);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::Pending)
    );
    atm_locale::acknowledge_notice(&n).unwrap();
    boot_to_serving(&n);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN).unwrap(),
        Some(LanguageNotice::Done)
    );
}
