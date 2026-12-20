//! 常量总表（密钥库规格 §1）。实现与测试都引用这里，不写死数字。所有「大小」按明文字节定义。
//! 标「II」的属于第 II 部分（同步与恢复码），阶段 A 只定义、不使用（规格 §0.1）。

/// 全部文档与 AAD 的版本；也是 `keyring.dpapi` 明文的 `v`。
pub const VAULT_FORMAT: u32 = 1;
/// `<数据目录>/vault/` 下的 keyring 文件名（§3.2）。
pub const KEYRING_FILE: &str = "keyring.dpapi";
/// `<数据目录>/` 下的密钥库目录。
pub const VAULT_DIR: &str = "vault";
/// DPAPI 的用途（entropy），与同步密钥的分开（ADR-020 §2.1）。
pub const KEYRING_ENTROPY: &[u8] = b"AyanamiTaskManager/secret-vault/v1";
/// `<数据目录>/vault/` 下运行私有目录的父目录（§6.7）。
pub const RUN_DIR: &str = "run";

pub const ENV_MAX: usize = 65_536;
/// 不补位的 base64url 编码 `n` 字节后的长度。
pub const fn b64url_len(n: usize) -> usize {
    n / 3 * 4
        + match n % 3 {
            0 => 0,
            1 => 2,
            _ => 3,
        }
}
/// keyring 明文的大小上限（评审 r3 P2-02；规格没有给数，取保守值 1 MiB）。一把 LK 在明文里约 60 字节，容得下
/// 上万次轮换与第 II 部分的 E4 字段；超过时读入当作损坏，写出前拒绝（不写一份自己读不回来的 keyring）。
pub const KEYRING_PLAIN_MAX: usize = 1_048_576;
/// `keyring.dpapi`（DPAPI 密文）的读取上限：明文上限加 DPAPI 的开销余量。读文件时按它有界读取。
pub const KEYRING_FILE_MAX: usize = KEYRING_PLAIN_MAX + 65_536;
/// 条目明文 JSON（§4.1 `{"note","v","value"}`）的大小上限：`FILE_MAX` 的 base64url、全部写成 `\u00XX` 的最长
/// 备注与固定开销。超过时解密前就当作损坏（评审 r3 P2-02）。
pub const ITEM_PLAIN_MAX: usize = b64url_len(FILE_MAX) + NOTE_MAX * 6 + 64;
pub const FILE_MAX: usize = 2_097_152;
/// 条目名的最大字符数；字符集 `[A-Za-z0-9_.-]`。
pub const NAME_MAX: usize = 128;
pub const NOTE_MAX: usize = 2_048;
/// 分组名的字符数（ATM-D-810）。
pub const GROUP_MAX: usize = 40;
pub const ITEMS_LOCAL_MAX: usize = 1_000;
/// （II）
pub const SYNC_ITEMS_MAX: usize = 500;
/// （II）
pub const SYNC_BYTES_MAX: usize = 33_554_432;
/// （II）
pub const TOMB_SOFT_MAX: usize = 10_000;
/// （II）天。
pub const TOMB_PURGE_AGE_DAYS: u32 = 365;
/// 天。
pub const HISTORY_KEEP_DAYS: u32 = 30;
pub const HISTORY_BYTES_MAX: u64 = 67_108_864;
/// 天。
pub const AUDIT_KEEP_DAYS: u32 = 365;
pub const AUDIT_KEEP_ROWS: u64 = 20_000;
/// 每项目。
pub const REQUEST_PENDING_MAX: usize = 5;
/// 天。
pub const REQUEST_TTL_DAYS: u32 = 7;
/// 授权命令名的最大字符数；`[a-z0-9][a-z0-9_-]*`。
pub const GRANT_NAME_MAX: usize = 64;
pub const ARGV_MAX: usize = 64;
pub const EXTRA_ARGS_MAX: usize = 32;
/// 固定参数与追加参数每项的字节上限。
pub const ARG_BYTES_MAX: usize = 4_096;
pub const BINDINGS_MAX: usize = 32;
pub const PLAIN_ENV_MAX: usize = 32;
pub const PLAIN_ENV_VALUE_MAX: usize = 4_096;
/// 环境变量名除首字符外的最大长度（`[A-Za-z_][A-Za-z0-9_]{0,127}`）。
pub const ENV_NAME_MAX: usize = 128;
/// 秒。
pub const TIMEOUT_DEFAULT_S: u32 = 600;
/// 秒。
pub const TIMEOUT_MAX_S: u32 = 7_200;
pub const RUN_CONCURRENCY: usize = 4;
/// 秒。
pub const CONFIRM_WAIT_S: u32 = 600;
/// 秒。
pub const PIPE_GRACE_S: u32 = 5;
pub const OUTPUT_RING: usize = 262_144;
pub const OUTPUT_CHUNK: usize = 8_192;
/// 秒。
pub const WAIT_MAX_S: u32 = 50;
/// 秒。
pub const OUTPUT_KEEP_S: u32 = 600;
pub const LINE_MAX: usize = 65_536;
pub const MASK_MIN: usize = 6;
pub const GUARD_FULL_MIN: usize = 8;
pub const GUARD_LINE_MIN: usize = 16;
pub const GUARD_BYTES_MAX: usize = 4_194_304;
pub const GUARD_PATTERNS_MAX: usize = 20_000;
/// 秒。
pub const GUARD_OLD_KEEP_S: u32 = 86_400;
/// 秒。
pub const REVEAL_SECONDS: u32 = 30;
/// 秒。
pub const CLIPBOARD_CLEAR_S: u32 = 30;
/// （II）天。
pub const BODY_GC_DAYS: u32 = 7;
/// （II）
pub const MEMBERS_MAX: usize = 64;
/// （II）
pub const REVOKED_MAX: usize = 256;
/// （II）秒。
pub const CHANGE_CLAIM_TTL_S: u32 = 3_600;
/// （II）秒。
pub const JOIN_TTL_S: u32 = 1_800;
pub const HINT_NAMES_MAX: usize = 8;
pub const KEY_BYTES: usize = 32;
pub const NONCE_BYTES: usize = 12;
pub const TAG_BYTES: usize = 16;
/// （II）
pub const SAS_BITS: u32 = 128;
/// （II）
pub const RECOVERY_PREFIX: &str = "atmv1:";
