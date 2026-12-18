//! 诊断不带走密钥库的内容（ADR-020 §2.2「诊断」；规格 §3.3；WI-01）：`doctor --offline` 只输出元数据与完整性结果，
//! 不导出表内容，也不读 `<数据目录>/vault/`。库里有密钥库数据、keyring 在时跑一遍，输出里没有任何密钥库的
//! 名字、密文与 keyring 的字节；数据根一个字节都不变。

mod support;

use support::*;

const NAME: &str = "VAULT_DOCTOR_SENTINEL";
const CIPHER: &[u8] = b"VAULT-DOCTOR-CIPHER-SENTINEL";
const KEYRING: &[u8] = b"VAULT-DOCTOR-KEYRING-SENTINEL";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn doctor_offline_reports_nothing_from_the_vault() {
    let root = bare_root("cli-vault-doctor");
    {
        let c = rusqlite::Connection::open(root.join("data").join("atm.sqlite")).unwrap();
        c.execute(
            "INSERT INTO vault_local (singleton, lk_active, version_seq, updated_at) VALUES (1, 1, 1, '2026-12-11T00:00:00.000Z')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO vault_items (id, name, kind, size, mode, lk_ver, nonce, cipher, version, created_at, updated_at)
             VALUES ('IT1', ?1, 'env', 1, 'LOCAL', 1, x'000102030405060708090a0b', ?2, 1, 'T', 'T')",
            rusqlite::params![NAME, CIPHER],
        )
        .unwrap();
    }
    std::fs::create_dir_all(root.join("data").join("vault")).unwrap();
    std::fs::write(
        root.join("data").join("vault").join("keyring.dpapi"),
        KEYRING,
    )
    .unwrap();
    let before = tree(&root);

    let run = atm_in(&root, &["--json", "doctor", "--offline"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let out = format!("{}{}", run.stdout, run.stderr);
    for needle in [
        NAME.to_owned(),
        String::from_utf8_lossy(CIPHER).into_owned(),
        hex(CIPHER),
        String::from_utf8_lossy(KEYRING).into_owned(),
        hex(KEYRING),
        "vault_items".to_owned(),
        "keyring".to_owned(),
    ] {
        assert!(!out.contains(&needle), "{needle} in {out}");
    }
    assert_eq!(tree(&root), before, "{}", tree_diff(&before, &tree(&root)));
}
