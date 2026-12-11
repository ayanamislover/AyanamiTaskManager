//! 编号的手算向量（规格 §10.5，WI-01）：`local_no` 拆分、规范化、格式化（N10 = B、`~` 后缀与后缀出口）、解析。

use atm_domain::keys::{self, KeyClass, RecordLetter};
use atm_domain::project_keys::{Candidates, KeyRef, Pick, ProjectKeys, pick_by_suffix};
use serde_json::Value;
use std::collections::BTreeMap;

fn vectors() -> Value {
    // 规格 §10.7 的向量目录（`sync-protocol/tests/vectors/desk/`），与 WI-06 的向量放在一起。
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sync-protocol/tests/vectors/desk/numbers.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn class(v: &Value) -> KeyClass {
    match v.as_str().unwrap() {
        "T" => KeyClass::Task,
        "B" => KeyClass::Blocker,
        "RR" => KeyClass::ReviewRequest,
        "RS" => KeyClass::ReviewSubmission,
        "D" => KeyClass::Record(RecordLetter::Decision),
        "R" => KeyClass::Record(RecordLetter::Other),
        other => panic!("class {other}"),
    }
}

fn project(case: &Value) -> ProjectKeys {
    let mut ak = BTreeMap::new();
    for (canon, c) in case["ak"].as_object().unwrap() {
        ak.insert(
            canon.clone(),
            Candidates {
                holder: c["holder"].as_str().map(str::to_owned),
                aliased: c["aliased"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_owned())
                    .collect(),
            },
        );
    }
    ProjectKeys::new("ATM", case["home"].as_i64(), ak)
}

#[test]
fn local_numbers_split_into_segment_and_number() {
    let v = vectors();
    for case in v["split"].as_array().unwrap() {
        let got = keys::split_local_no(case["localNo"].as_i64().unwrap());
        assert_eq!(
            got,
            Some((case["segment"].as_i64(), case["n"].as_i64().unwrap())),
            "{case}"
        );
        let (segment, n) = got.unwrap();
        if let Some(s) = segment {
            assert_eq!(keys::encode_local_no(s, n), case["localNo"].as_i64());
        }
    }
    for bad in v["invalid"].as_array().unwrap() {
        assert_eq!(keys::split_local_no(bad.as_i64().unwrap()), None, "{bad}");
    }
    assert_eq!(keys::encode_local_no(10_000, 1), None);
    assert_eq!(keys::encode_local_no(1, 1_000_000), None);
}

#[test]
fn formatting_follows_n10_and_the_suffix_rules() {
    for case in vectors()["format"].as_array().unwrap() {
        let k = project(case);
        let got = k.format(class(&case["class"]), case["localNo"].as_i64().unwrap());
        assert_eq!(got, case["want"].as_str().unwrap(), "{case}");
        assert!(got.len() <= 40, "task_key limit");
    }
}

#[test]
fn parsing_canonicalises_before_any_ambiguity_check() {
    for case in vectors()["parse"].as_array().unwrap() {
        let k = project(case);
        let input = case["input"].as_str().unwrap();
        let got = k.parse_key(class(&case["class"]), input);
        let want = &case["want"];
        if want.is_null() {
            assert_eq!(got, None, "{case}");
            continue;
        }
        if let Some(id) = want["id"].as_str() {
            assert_eq!(got, Some(KeyRef::Id(id.into())), "{case}");
            continue;
        }
        if let Some(suffix) = want["suffix"].as_str() {
            let Some(KeyRef::Suffix {
                local_no,
                canon,
                suffix: s,
            }) = got
            else {
                panic!("{case}: {got:?}");
            };
            assert_eq!(s, suffix);
            assert_eq!(local_no, want["no"].as_i64().unwrap());
            assert_eq!(canon, want["canon"].as_str().unwrap());
            let cands = k.candidates(&canon).unwrap().all();
            let picked = match pick_by_suffix(&cands, &s) {
                Pick::One(id) => Some(id.to_owned()),
                Pick::None => None,
                Pick::Many(m) => panic!("{m:?}"),
            };
            assert_eq!(picked.as_deref(), want["pick"].as_str(), "{case}");
            continue;
        }
        assert_eq!(
            got,
            Some(KeyRef::No {
                local_no: want["no"].as_i64().unwrap(),
                canon: want["canon"].as_str().unwrap().into(),
                ambiguous: want["ambiguous"].as_bool().unwrap(),
            }),
            "{case}"
        );
    }
}

#[test]
fn every_formatted_key_parses_back_to_its_number() {
    // 格式化出的编号总能直接写（§2.11）：解析回同一条、且写入不歧义。
    let holder = "01JFZ8M2Q4G7R5T6Y8V97RX4QD";
    let mut ak = BTreeMap::new();
    ak.insert(
        "ATM-T-0012".to_string(),
        Candidates {
            holder: Some("01JFZ8M2Q4G7R5T6Y8V9K2M9QF".into()),
            aliased: vec![holder.into()],
        },
    );
    ak.insert(
        "ATM-S1-T-0012".to_string(),
        Candidates {
            holder: Some(holder.into()),
            aliased: vec!["01JFZ8M2Q4G7R5T6Y8V9K2M9QF".into()],
        },
    );
    let k = ProjectKeys::new("ATM", Some(2), ak);
    for no in [12, 13, 2_000_012, 2_000_013, 4_000_001, 5_000_007] {
        let key = k.task(no);
        match k.parse_key(KeyClass::Task, &key).unwrap() {
            KeyRef::No {
                local_no,
                ambiguous,
                ..
            } => {
                assert_eq!(local_no, no, "{key}");
                assert!(!ambiguous, "{key}");
            }
            KeyRef::Suffix { local_no, .. } => assert_eq!(local_no, no, "{key}"),
            KeyRef::Id(id) => assert_eq!(id, holder),
        }
    }
    // 显示用编号：机器内序号与段机器号。
    assert_eq!(k.display_no(12), (12, None));
    assert_eq!(k.display_no(2_000_012), (12, Some(1)));
    assert_eq!(k.site_of(12), Some(2));
    assert_eq!(k.site_of(2_000_012), Some(1));
}

#[test]
fn a_never_synced_project_formats_and_parses_exactly_as_before() {
    let k = ProjectKeys::legacy("ATM");
    for no in [1, 12, 999, 12_345, 2_000_012] {
        assert_eq!(k.task(no), keys::task_key("ATM", no));
        assert_eq!(k.blocker(no), keys::blocker_key("ATM", no));
        assert_eq!(k.review_request(no), keys::review_request_key("ATM", no));
        assert_eq!(
            k.review_submission(no),
            keys::review_submission_key("ATM", no)
        );
        assert_eq!(
            k.record(RecordLetter::Decision, no),
            keys::record_key("ATM", RecordLetter::Decision, no)
        );
        assert_eq!(k.display_no(no), (no, None));
        assert_eq!(k.site_of(no), None);
    }
    for input in [
        "ATM-T-12",
        "atm-t-0012",
        "ATM-T-9007199254740991",
        "ATM-T-9007199254740992",
        "ATM-S1-T-12",
        "ATM-T-12~ABCDEF",
        "ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2",
        "OTHER-T-1",
    ] {
        let legacy = keys::parse_task_key("ATM", input);
        let got = match k.parse_key(KeyClass::Task, input) {
            Some(KeyRef::No { local_no, .. }) => Some(local_no),
            None => None,
            other => panic!("{input}: {other:?}"),
        };
        assert_eq!(got, legacy, "{input}");
    }
    let rec = k.parse_record("ATM-D-98");
    assert_eq!(rec, None, "W-012: records keep their three digits");
}

#[test]
fn project_code_candidates_cover_both_readings_of_a_machine_segment() {
    assert_eq!(keys::project_code_candidates("atm-t-0012", "T"), ["ATM"]);
    assert_eq!(
        keys::project_code_candidates("MY-APP-T-12", "T"),
        ["MY-APP"]
    );
    assert_eq!(
        keys::project_code_candidates("ATM-S1-T-0012", "T"),
        ["ATM-S1", "ATM"]
    );
    assert_eq!(
        keys::project_code_candidates("ATM-S1-T-0012~7RX4QD", "T"),
        ["ATM-S1", "ATM"]
    );
    assert_eq!(
        keys::project_code_candidates("ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2", "T"),
        ["ATM"]
    );
    // 完整 ID 写法：代码就是 `~` 前面的整段，含 `-T-` 的合法代码也一样（评审第 2 轮 P1-03）。
    for letter in ["T", "D", "R"] {
        assert_eq!(
            keys::project_code_candidates("A-T-B~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2", letter),
            ["A-T-B"]
        );
    }
    assert!(keys::project_code_candidates("ATM-X-12", "T").is_empty());
    assert!(keys::project_code_candidates("-T-12", "T").is_empty());
}
