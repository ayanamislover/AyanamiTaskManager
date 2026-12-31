//! 指纹与以前的版本逐条一致：升级前写的 op_id，升级后照样认得出来。期望由 node 按 RFC 8785 独立算出，已冻结
//! （生成器在 tag v3.10.2）。

use atm_service::fp::canon_v2;
use serde_json::{Map, Value, json};

/// 带类型标签的编码：`["u"]` 是缺省（对象里不出现，数组里是 null），`["n", 位模式]` 是 f64，其余照字面。
fn decode(v: &Value) -> Option<Value> {
    Some(match v[0].as_str().unwrap() {
        "u" => return None,
        "z" => Value::Null,
        "b" | "s" => v[1].clone(),
        "n" => json!(f64::from_bits(
            u64::from_str_radix(v[1].as_str().unwrap(), 16).unwrap()
        )),
        "a" => Value::Array(
            v[1].as_array()
                .unwrap()
                .iter()
                .map(|x| decode(x).unwrap_or_default())
                .collect(),
        ),
        "o" => Value::Object(
            v[1].as_array()
                .unwrap()
                .iter()
                .filter_map(|e| Some((e[0].as_str().unwrap().to_owned(), decode(&e[1])?)))
                .collect::<Map<_, _>>(),
        ),
        other => panic!("unknown tag {other}"),
    })
}

#[test]
fn fingerprints_match_what_earlier_versions_stored() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/fp-vectors.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let list = v["v2"].as_array().unwrap();
    assert!(list.len() > 300);
    for case in list {
        let input = decode(&case["input"]).unwrap_or_default();
        assert_eq!(
            canon_v2(&input),
            case["fp"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}

/// 02 §3.4：「缺失」与「显式 null」是两个请求。
#[test]
fn missing_and_null_are_different_requests() {
    assert_ne!(
        canon_v2(&json!({ "a": 1 })),
        canon_v2(&json!({ "a": 1, "b": null }))
    );
}
