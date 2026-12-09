//! 首次升级提示的资格（ADR-018 第 2 节「升级的老用户」）与真实的启动流程拼在一起验收。
//!
//! 宿主的做法照搬到这里：启动 runtime 之前 `atm_locale::first_run(n, || cv::had_data(..))`，第一次进入
//! `Serving` 之后 `atm_locale::settle_notice(n, resolved, source_root 不为空)`。生效语言固定成「系统、英文」，
//! 不读机器的显示语言。
//!
//! 每个新装中断用例都按顺序断言三件事：先断言恢复后真的进入了 `Serving`；再断言数据来源仍是新装
//! （清单 `source_root` 为空，偏好文件里的 `hadData` 为假）；最后才断言记录为 `none`。
//! 「发布未完成（`PUBLISHING`、尚未改名）」这一个中断点依赖 `Restart` 的前置修复（ATM-T-1239），由 T-1235 验收。

mod support;

use atm_locale::{
    FirstRun, Lang, LanguageNotice, Preference, PrefsRead, Resolved, Source, first_run, read_prefs,
    settle_notice,
};
use atm_runtime::Started;
use atm_store::conversion::{self as cv, Layout, ManifestState};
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

/// 启动一次，必须进入 `Serving`；返回清单的 `source_root` 是否不为空（宿主第二步的 `converted`）。
fn boot_to_serving(n: &std::path::Path, legacy: &std::path::Path) -> bool {
    let events = Events::default();
    let serving = match atm_runtime::start(&options(n, legacy, &events)).expect("the boot fails") {
        Started::Serving(s) => s,
        Started::Conflict(c) => panic!("not serving: conflict {}", c.state.reason),
    };
    let converted = match cv::read_manifest(&Layout::new(n)) {
        ManifestState::Present(m) => m.source_root.is_some(),
        _ => panic!("serving without a manifest"),
    };
    drop(serving);
    converted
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
    let (n, l) = (d.join("N"), d.join("L-missing"));
    std::fs::create_dir_all(n.join("runtime").join("logs")).unwrap();
    std::fs::write(n.join("runtime").join("host.json"), "{}").unwrap();
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    // 一：真的进入了 Serving。
    let converted = boot_to_serving(&n, &l);
    // 二：数据来源仍是新装。
    assert!(!converted, "source_root must stay empty");
    assert_eq!(had_data(&n), Some(false));
    // 三：记录为 none。
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// 新装英文系统，发布完成但尚未进入 `Serving` 时被打断：下次启动走 `Published`，`hadData` 已在第一步固定。
#[test]
fn a_fresh_install_interrupted_after_publishing_is_not_prompted() {
    let d = dir("lang-fresh-after-publish");
    let (n, l) = (d.join("N"), d.join("L-missing"));
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    // 上一次启动做完了 S1 的发布，在开放入口之前退出（没有进入 Serving，第二步没有执行）。
    cv::fresh_install(&Layout::new(&n), "g-fresh", T).unwrap();
    assert!(
        cv::had_data(&Layout::new(&n)),
        "the publication is there now"
    );
    // 再次启动：偏好文件已经有了，第一步不改它。
    assert_eq!(host_first_run(&n), FirstRun::Existing);
    let converted = boot_to_serving(&n, &l);
    assert!(!converted, "source_root must stay empty");
    assert_eq!(had_data(&n), Some(false));
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// 新装英文系统，发布未完成时被打断（ADR-018 r4 P2-02，前置修复 ATM-T-1239）：上一次启动的 S1 写下了
/// `PUBLISHING` 的清单、建好的空库还在 staging，没来得及改名发布。下次启动判定为 `Restart`，丢弃后重新建库。
#[test]
fn a_fresh_install_interrupted_while_publishing_is_not_prompted() {
    let d = dir("lang-fresh-publishing");
    let (n, l) = (d.join("N"), d.join("L-missing"));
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
        cv::decide(&layout, false),
        cv::Startup::Restart {
            generation: interrupted.into()
        }
    );
    // 再次启动：偏好文件已经有了，第一步不改它（这时 `N` 里有清单与 staging，重新判定会得出「有过数据」）。
    assert_eq!(host_first_run(&n), FirstRun::Existing);
    // 一：真的进入了 Serving，而且是重新发布的一代。
    let converted = boot_to_serving(&n, &l);
    let m = match cv::read_manifest(&layout) {
        ManifestState::Present(m) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(m.phase, cv::Phase::Published);
    assert_ne!(m.generation, interrupted, "the attempt is discarded");
    // 二：数据来源仍是新装。
    assert!(!converted, "source_root must stay empty");
    assert_eq!(m.source_root, None);
    assert_eq!(had_data(&n), Some(false));
    // 三：记录为 none。
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::None)
    );
}

/// r4 P2-01：已有 3.x 发布物、清单缺失、没有偏好文件的英文系统。启动走隔离、重新建库（`source_root` 仍为空），
/// 资格靠第一步记下的 `hadData` 认出来。
#[test]
fn a_publication_without_a_manifest_is_quarantined_and_still_prompted() {
    let d = dir("lang-quarantine-missing");
    let (n, l) = (d.join("N"), d.join("L-missing"));
    std::fs::create_dir_all(n.join("data")).unwrap();
    std::fs::write(n.join("data").join("atm.sqlite"), b"an old 3.x database").unwrap();
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: true });
    let converted = boot_to_serving(&n, &l);
    assert!(!converted, "the rebuilt database is a fresh one");
    assert!(
        std::fs::read_dir(n.join("quarantine"))
            .unwrap()
            .next()
            .is_some(),
        "the old publication was quarantined"
    );
    assert_eq!(had_data(&n), Some(true));
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Pending)
    );
}

/// 同上，清单损坏。
#[test]
fn a_publication_with_a_corrupt_manifest_is_quarantined_and_still_prompted() {
    let d = dir("lang-quarantine-corrupt");
    let (n, l) = (d.join("N"), d.join("L-missing"));
    std::fs::create_dir_all(n.join("data")).unwrap();
    std::fs::write(n.join("data").join("atm.sqlite"), b"an old 3.x database").unwrap();
    std::fs::write(n.join("conversion.json"), "{ torn").unwrap();
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: true });
    // 一：真的进入了 Serving。
    let converted = boot_to_serving(&n, &l);
    // 二：来源是隔离后重建的新库，旧发布物在隔离区；hadData 仍是第一步记下的真。
    assert!(!converted, "the rebuilt database is a fresh one");
    assert!(
        std::fs::read_dir(n.join("quarantine"))
            .unwrap()
            .next()
            .is_some(),
        "the old publication was quarantined"
    );
    assert_eq!(had_data(&n), Some(true));
    // 三：资格为 pending。
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Pending)
    );
}

/// 2.x 转换来的英文系统：`N` 是空的（`hadData` 为假），资格靠清单的 `source_root`。
#[test]
fn a_conversion_from_2x_is_prompted() {
    let d = dir("lang-converted");
    let n = d.join("N");
    let l = legacy_root(&d);
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: false });
    let converted = boot_to_serving(&n, &l);
    assert!(converted, "a conversion writes source_root");
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Pending)
    );
}

/// 评审 r1 P2-04：2.x 转换被打断（导入中、改名之后），下次启动恢复转换。
/// 顺序断言：恢复后进入 Serving → 来源是 2.x 转换（source_root 不为空）、hadData 是第一步记下的假 → pending。
#[test]
fn an_interrupted_conversion_is_prompted_after_it_resumes() {
    for (name, stop_at) in [
        ("lang-conversion-importing", cv::Step::Importing),
        ("lang-conversion-renamed", cv::Step::Renamed),
    ] {
        let d = dir(name);
        let n = d.join("N");
        let l = legacy_root(&d);
        assert_eq!(
            host_first_run(&n),
            FirstRun::Written { had_data: false },
            "{name}"
        );
        // 上一次启动的转换在这一步被杀（不做任何收尾）。
        let mut hook = |step: cv::Step| step != stop_at;
        let interrupted = cv::run(
            &Layout::new(&n),
            cv::RunOptions {
                at: T,
                generation: "g-interrupted",
                legacy_root: &l,
                allow_real_data_root: false,
                real_data_root: None,
                secrets_check: Some(atm_runtime::secrets::check),
                accept_unconvertible: &[],
                hook: &mut hook,
                progress: None,
            },
        );
        assert!(
            matches!(interrupted, Err(cv::Error::Interrupted(_))),
            "{name}: {interrupted:?}"
        );
        // 再次启动：偏好文件已有，第一步不改它。
        assert_eq!(host_first_run(&n), FirstRun::Existing, "{name}");
        let converted = boot_to_serving(&n, &l);
        assert!(
            converted,
            "{name}: the resumed conversion writes source_root"
        );
        assert_eq!(had_data(&n), Some(false), "{name}");
        assert_eq!(
            settle_notice(&n, SYSTEM_EN, converted).unwrap(),
            Some(LanguageNotice::Pending),
            "{name}"
        );
    }
}

/// 已有 3.x 数据（正常发布过）的英文系统：提示；处理之前每次启动都还是 pending。
#[test]
fn an_existing_3x_install_is_prompted_until_handled() {
    let d = dir("lang-existing");
    let (n, l) = (d.join("N"), d.join("L-missing"));
    // 3.3 之前的版本已经建过库：没有偏好文件。
    assert!(!boot_to_serving(&n, &l));
    assert_eq!(host_first_run(&n), FirstRun::Written { had_data: true });
    let converted = boot_to_serving(&n, &l);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Pending)
    );
    let converted = boot_to_serving(&n, &l);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Pending)
    );
    atm_locale::acknowledge_notice(&n).unwrap();
    let converted = boot_to_serving(&n, &l);
    assert_eq!(
        settle_notice(&n, SYSTEM_EN, converted).unwrap(),
        Some(LanguageNotice::Done)
    );
}
