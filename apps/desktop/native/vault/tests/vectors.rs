//! 规格 §9 的向量（`docs/vectors/vault/vectors.json`，WI-00 交付）里 WI-01 负责的部分：
//! §9.2 的 `K_local`、§9.3 的本机条目 AAD、§9.4 的本机条目明文与密文、§9.9 的 `lp` 空字段。

use atm_vault::codec::{Field, lp, to_hex};
use atm_vault::local::{
    Kind, Sealed, encode_plain, k_local, local_aad, open_item, seal_item_with_nonce,
};
use atm_vault::secret::Key32;
use serde_json::Value;
use std::path::Path;

fn vectors() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../docs/vectors/vault/vectors.json");
    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn key(text: &str) -> Key32 {
    Key32::from_bytes(hex(text).try_into().unwrap())
}

#[test]
fn local_item_vectors_match() {
    let v = vectors();
    let (i, e) = (&v["inputs"], &v["expected"]);
    let s = |o: &Value, k: &str| o[k].as_str().unwrap().to_owned();
    let lk = key(&s(i, "lk1"));
    let id = s(i, "item_id");
    let ver = u32::try_from(i["lk_ver"].as_u64().unwrap()).unwrap();
    let value = s(i, "value_utf8");

    assert_eq!(to_hex(k_local(&lk).expose_secret()), s(e, "k_local"));
    assert_eq!(to_hex(&local_aad(&id, ver, Kind::Env)), s(e, "aad_local"));
    assert_eq!(
        encode_plain(value.as_bytes(), "").expose_secret(),
        s(e, "local_pt").as_bytes()
    );
    let nonce: [u8; 12] = hex(&s(i, "nonce")).try_into().unwrap();
    let sealed =
        seal_item_with_nonce(&lk, &id, ver, Kind::Env, value.as_bytes(), "", &nonce).unwrap();
    assert_eq!(to_hex(&sealed.cipher), s(e, "local_ct"));
    let opened = open_item(
        &lk,
        &id,
        ver,
        Kind::Env,
        &Sealed {
            nonce: nonce.to_vec(),
            cipher: hex(&s(e, "local_ct")),
        },
    )
    .unwrap();
    assert_eq!(opened.value.expose_secret(), value.as_bytes());
    assert_eq!(opened.note.expose_secret(), "");
    assert_eq!(
        to_hex(&lp(&[Field::Str(""), Field::Str("0")])),
        s(e, "lp_empty_zero")
    );
}

/// 阳性对照：期望值改一位，比对必须不等（防止用例读错字段后空转）。
#[test]
fn a_changed_expectation_is_detected() {
    let v = vectors();
    let mut ct = v["expected"]["local_ct"].as_str().unwrap().to_owned();
    let flipped = if ct.ends_with('0') { '1' } else { '0' };
    ct.pop();
    ct.push(flipped);
    let i = &v["inputs"];
    let lk = key(i["lk1"].as_str().unwrap());
    let nonce: [u8; 12] = hex(i["nonce"].as_str().unwrap()).try_into().unwrap();
    let sealed = seal_item_with_nonce(
        &lk,
        i["item_id"].as_str().unwrap(),
        1,
        Kind::Env,
        i["value_utf8"].as_str().unwrap().as_bytes(),
        "",
        &nonce,
    )
    .unwrap();
    assert_ne!(to_hex(&sealed.cipher), ct);
}

/// §9.8：授权摘要（WI-03）。`D` 的每个字段从向量的 `inputs.grant` 取。
#[test]
fn grant_digest_vector_matches() {
    use atm_vault::digest::{Binding, Definition};
    let v = vectors();
    let g = &v["inputs"]["grant"];
    let s = |k: &str| g[k].as_str().map(str::to_owned);
    let def = Definition {
        project: s("project").unwrap(),
        name: s("name").unwrap(),
        program: s("program").unwrap(),
        interpreter: s("interpreter"),
        argv: g["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_owned())
            .collect(),
        cwd: s("cwd").unwrap(),
        env: g["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
            .collect(),
        bindings: g["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| Binding {
                item: b["item"].as_str().unwrap().to_owned(),
                env: b["env"].as_str().unwrap().to_owned(),
                as_: b["as"].as_str().unwrap().to_owned(),
            })
            .collect(),
        allow_extra_args: g["allow_extra_args"].as_u64() == Some(1),
        confirm: g["confirm"].as_u64() == Some(1),
        session: s("session"),
        expires_at: s("expires_at"),
        timeout_s: u32::try_from(g["timeout_s"].as_u64().unwrap()).unwrap(),
    };
    assert_eq!(def.jcs(), v["expected"]["def_jcs"].as_str().unwrap());
    assert_eq!(
        def.def_digest(),
        v["expected"]["def_digest"].as_str().unwrap()
    );
}

/// §9.9：编码片段（WI-03 遮罩与 WI-04 防线共用）。
#[test]
fn encoding_pieces_vector_matches() {
    let v = vectors();
    let value = v["inputs"]["enc_value_utf8"].as_str().unwrap();
    let got: Vec<String> = atm_vault::enc::enc(value.as_bytes())
        .into_iter()
        .map(|p| String::from_utf8(p).unwrap())
        .collect();
    let want: Vec<String> = v["expected"]["enc"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got, want);
}
