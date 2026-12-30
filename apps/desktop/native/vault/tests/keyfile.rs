//! `keyring.dpapi` 的读写（规格 §3.2）：自检、原子替换、受保护 ACL、解不开即不可用。
//! 这里的 DPAPI 是假的（异或一个用例常量）：真实 DPAPI 的往返在 `atm-runtime` 的接线用例里，带测试专用的用途。

#[cfg(windows)]
use atm_vault::acl;
use atm_vault::keyfile::{KeyringError, KeyringFile, Sealer, self_test};
use atm_vault::keyring::Keyring;
use atm_vault::secret::Key32;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("vault-keyfile")
        .join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// 假 DPAPI：带一个前缀并逐字节异或。`broken` 置位后一律失败（DPAPI 不可用）。
#[derive(Clone, Default)]
struct Fake {
    mask: u8,
    broken: Arc<AtomicBool>,
}

impl Sealer for Fake {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        if self.broken.load(Ordering::SeqCst) {
            return None;
        }
        let mut out = b"FAKE".to_vec();
        out.extend(data.iter().map(|b| b ^ (0x5a ^ self.mask)));
        Some(out)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if self.broken.load(Ordering::SeqCst) {
            return None;
        }
        let body = sealed.strip_prefix(b"FAKE")?;
        Some(body.iter().map(|b| b ^ (0x5a ^ self.mask)).collect())
    }
}

/// 不加密的「DPAPI」：自检必须拒绝它（密文里含明文）。
struct Identity;
impl Sealer for Identity {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        Some(sealed.to_vec())
    }
}

/// 加密正常、解密总得到别的东西。
struct Lossy;
impl Sealer for Lossy {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>> {
        Some(data.iter().map(|b| !b).collect())
    }
    fn unprotect(&self, _: &[u8]) -> Option<Vec<u8>> {
        Some(vec![0; 16])
    }
}

#[test]
fn the_self_test_refuses_anything_but_a_real_round_trip() {
    assert!(self_test(&Fake::default()));
    let broken = Fake::default();
    broken.broken.store(true, Ordering::SeqCst);
    assert!(!self_test(&broken));
    assert!(!self_test(&Identity), "plaintext inside the sealed bytes");
    assert!(!self_test(&Lossy));
}

#[test]
fn a_saved_keyring_reads_back_and_leaves_no_temp_file() {
    let d = dir("round-trip");
    let vault = d.join("vault");
    let file = KeyringFile::new(&vault, Box::new(Fake::default()));
    assert!(file.load().unwrap().is_none(), "no file yet");
    let mut k = Keyring::empty();
    k.add_lk(Key32::from_bytes([0x41; 32]));
    file.save(&k).unwrap();
    // 第二次保存走替换已有文件的路径。
    k.add_lk(Key32::from_bytes([0x42; 32]));
    file.save(&k).unwrap();
    let back = file.load().unwrap().unwrap();
    assert_eq!(back.lk_versions(), vec![1, 2]);
    assert_eq!(back.lk(1).unwrap().expose_secret(), &[0x41; 32]);
    let names: Vec<String> = fs::read_dir(&vault)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["keyring.dpapi".to_owned()]);
    // 文件里没有钥匙的明文（假 DPAPI 也必须改写全部字节）。
    let raw = fs::read(file.path()).unwrap();
    assert!(!raw.windows(32).any(|w| w == [0x41; 32]));
    assert!(!String::from_utf8_lossy(&raw).contains("QUFB"));
}

/// 换了 Windows 用户（另一个用户的 DPAPI 解不开）、文件被改、内容不是 keyring：都读不出来，不当作空。
#[test]
fn a_keyring_that_does_not_open_is_an_error_not_an_empty_vault() {
    let d = dir("unsealable");
    let vault = d.join("vault");
    let mut k = Keyring::empty();
    k.add_lk(Key32::from_bytes([1; 32]));
    KeyringFile::new(&vault, Box::new(Fake::default()))
        .save(&k)
        .unwrap();
    let other_user = KeyringFile::new(
        &vault,
        Box::new(Fake {
            mask: 0x33,
            ..Fake::default()
        }),
    );
    assert!(matches!(
        other_user.load(),
        Err(KeyringError::Corrupt | KeyringError::Unsealable)
    ));
    let mut tampered = fs::read(vault.join("keyring.dpapi")).unwrap();
    tampered.truncate(2);
    fs::write(vault.join("keyring.dpapi"), &tampered).unwrap();
    assert!(matches!(
        KeyringFile::new(&vault, Box::new(Fake::default())).load(),
        Err(KeyringError::Unsealable)
    ));
}

/// DPAPI 坏掉时不写任何东西（不退回明文）。
#[test]
fn a_failing_dpapi_writes_nothing() {
    let d = dir("broken");
    let vault = d.join("vault");
    let fake = Fake::default();
    fake.broken.store(true, Ordering::SeqCst);
    let mut k = Keyring::empty();
    k.add_lk(Key32::from_bytes([1; 32]));
    assert!(matches!(
        KeyringFile::new(&vault, Box::new(fake)).save(&k),
        Err(KeyringError::Protect)
    ));
    assert!(!vault.join("keyring.dpapi").exists());
}

/// §3.2：目录与文件都是仅当前用户 + SYSTEM 的受保护 ACL（`P`，不继承上层）。
#[cfg(windows)]
#[test]
fn the_directory_and_the_file_carry_the_protected_acl() {
    let d = dir("acl");
    let vault = d.join("vault");
    let mut k = Keyring::empty();
    k.add_lk(Key32::from_bytes([1; 32]));
    let file = KeyringFile::new(&vault, Box::new(Fake::default()));
    file.save(&k).unwrap();
    let sid = acl::current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-"), "{sid}");
    // `D:<标志>(ACE)(ACE)…`；读回时系统会加上 `AI`（自动继承），要求的是标志里有 `P`（受保护）。
    let ace_set = |sddl: &str| -> Vec<String> {
        let rest = sddl
            .strip_prefix("D:")
            .unwrap_or_else(|| panic!("no DACL: {sddl}"));
        let open = rest.find('(').unwrap_or(rest.len());
        let (flags, body) = rest.split_at(open);
        if !flags.contains('P') {
            return vec![format!("not protected: {sddl}")];
        }
        let mut aces: Vec<String> = body
            .split(')')
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_start_matches('(').to_owned())
            .collect();
        aces.sort();
        aces
    };
    let dir_acl = acl::dacl_sddl(&vault).unwrap();
    assert_eq!(
        ace_set(&dir_acl),
        ace_set(&acl::canonical_sddl(&acl::dir_sddl(&sid)).unwrap()),
        "{dir_acl}"
    );
    let file_acl = acl::dacl_sddl(&file.path()).unwrap();
    assert_eq!(
        ace_set(&file_acl),
        ace_set(&acl::canonical_sddl(&acl::file_sddl(&sid)).unwrap()),
        "{file_acl}"
    );
    // 阳性对照：一个普通文件继承来的 ACL 不满足这个断言。
    fs::write(d.join("plain.txt"), b"x").unwrap();
    let plain = acl::dacl_sddl(&d.join("plain.txt")).unwrap();
    assert_ne!(
        ace_set(&plain),
        ace_set(&acl::canonical_sddl(&acl::file_sddl(&sid)).unwrap()),
        "{plain}"
    );
}

/// 同上，权限位：只有本人能进目录、能读文件。
#[cfg(not(windows))]
#[test]
fn the_directory_and_the_file_are_for_the_user_only() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir("mode");
    let file = KeyringFile::new(&d.join("vault"), Box::new(Fake::default()));
    file.save(&Keyring::empty()).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d.join("vault")), 0o700);
    assert_eq!(mode(&file.path()), 0o600);
}

/// 评审 r3 P2-02：keyring 文件有界读取。文件超过 `KEYRING_FILE_MAX`、解出的明文超过 `KEYRING_PLAIN_MAX` 都当作
/// 损坏（不读进任意大的文件、不解析任意大的明文）；正好在上限内的照常读。写出前也按明文上限拒绝。
#[test]
fn oversized_keyrings_are_refused_on_read_and_write() {
    use atm_vault::limits::{KEYRING_FILE_MAX, KEYRING_PLAIN_MAX};
    let d = dir("oversized");
    let file = KeyringFile::new(&d, Box::new(Fake::default()));
    let mut k = Keyring::empty();
    k.add_lk(Key32::from_bytes([3; 32]));
    file.save(&k).unwrap();
    // 合法 JSON，正好填到明文上限：读得回。
    let key = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM";
    let head = format!(r#"{{"lk":[{{"key":"{key}","ver":1}}],"v":1,"pad":""#);
    let fill = KEYRING_PLAIN_MAX - head.len() - 2;
    let exact = format!("{head}{}\"}}", "x".repeat(fill));
    assert_eq!(exact.len(), KEYRING_PLAIN_MAX);
    let seal = |plain: &[u8]| Fake::default().protect(plain).unwrap();
    fs::write(file.path(), seal(exact.as_bytes())).unwrap();
    assert_eq!(file.load().unwrap().unwrap().lk_versions(), vec![1]);
    // 明文多一个字节：损坏。
    let over = format!("{head}{}\"}}", "x".repeat(fill + 1));
    fs::write(file.path(), seal(over.as_bytes())).unwrap();
    assert!(matches!(file.load(), Err(KeyringError::Corrupt)));
    // 文件本身超过读取上限：不解密，直接损坏。
    fs::write(file.path(), vec![b'F'; KEYRING_FILE_MAX + 1]).unwrap();
    assert!(matches!(file.load(), Err(KeyringError::Corrupt)));
    // 写出：明文超过上限的 keyring 不落盘，原文件不变。
    fs::write(file.path(), seal(exact.as_bytes())).unwrap();
    let before = fs::read(file.path()).unwrap();
    let big = Keyring::parse(&atm_vault::secret::SecretBytes::new(exact.into_bytes())).unwrap();
    let mut bigger = big;
    bigger.add_lk(Key32::from_bytes([4; 32]));
    assert!(matches!(file.save(&bigger), Err(KeyringError::Corrupt)));
    assert_eq!(fs::read(file.path()).unwrap(), before);
}
