//! 常量总表（`docs/multi-device-sync.md` §1）。测试引用这里的常量，不写死数字。
//!
//! 所有「大小」都按**明文字节**定义：写入方只看明文长度，§5.1 证明了明文上限蕴含封装后的片数上限
//! （[`crate::desk::envelope`] 封装后再核对一遍）。时长用 [`Duration`]；一行里有两个值的拆成两个常量。

use std::time::Duration;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

pub const PROTOCOL_LEVEL: u32 = 1;
pub const KEY_PREFIX: &str = "atm2";
pub const HKDF_SALT: &str = "atm-desk/v1";
pub const PAIRING_PREFIX: &str = "atmd1:";
pub const PAIRING_TTL: Duration = Duration::from_secs(DAY);
pub const MAX_SITE: u16 = 9_999;
pub const ROSTER_MAX_ENTRIES: usize = 256;
pub const NO_SEGMENT: u64 = 1_000_000;
pub const NO_MAX_IN_SEGMENT: u64 = 999_999;
pub const SUFFIX_MIN: usize = 6;
pub const SUFFIX_MAX: usize = 11;
/// 2⁵³ − 1。
pub const MAX_Q: u64 = (1 << 53) - 1;
pub const PART_CHARS: usize = 160_000;
/// 最终序列化后的完整明文：批、段、分区、B 对象、大镜像块（每个对象整体）。
pub const OBJECT_MAX_PLAINTEXT: usize = 4 * MIB;
/// 一条事务记录序列化后的上限（给批的外壳留 1 KiB，§5.8）。
pub const RECORD_MAX: usize = OBJECT_MAX_PLAINTEXT - KIB;
/// 大镜像每块的原始字节数（base64url 后 4,194,048 字符，§5.11）。
pub const CHUNK_RAW_MAX: usize = 3_145_536;
/// 名册、设备文档、清单、领取文档、项目清单。
pub const MUTABLE_MAX_PLAINTEXT: usize = 112 * KIB;
/// 清单到这里就先做流退休（§6.9）。
pub const MUTABLE_SOFT_PLAINTEXT: usize = 84 * KIB;
/// 镜像或事件超过就外置（§5.11）。
pub const LARGE_MIRROR_BYTES: usize = 160 * KIB;
pub const SEGMENT_TARGET_BYTES: usize = 128 * KIB;
pub const SEGMENT_EVERY: Duration = Duration::from_secs(HOUR);
/// 或者自己的批超过这么多个（§6.9）。
pub const SEGMENT_EVERY_BATCHES: usize = 64;
pub const PARTITION_TARGET_BYTES: usize = MIB;
/// 分区前缀最长的 hex 位数。
pub const PARTITION_MAX_PREFIX: usize = 8;
/// 某条流未覆盖日志的明文。
pub const CHECKPOINT_LOG_BYTES: usize = 4 * MIB;
pub const CHECKPOINT_EVERY: Duration = Duration::from_secs(7 * DAY);
pub const GC_GRACE: Duration = Duration::from_secs(7 * DAY);
/// 满额清理时的 `GC_GRACE`。
pub const GC_GRACE_FULL: Duration = Duration::from_secs(HOUR);
pub const ORPHAN_GRACE: Duration = Duration::from_secs(HOUR);
/// 发件记录被一份已生效这么久的清单覆盖后才删。
pub const OUTBOX_KEEP: Duration = Duration::from_secs(30 * DAY);
pub const CONFLICT_KEEP: Duration = Duration::from_secs(180 * DAY);
pub const VERSION_META_KEEP: Duration = Duration::from_secs(180 * DAY);
pub const BRIEF_CONFLICT_WINDOW: Duration = Duration::from_secs(7 * DAY);
pub const BRIEF_CONFLICT_ROWS: usize = 3;
pub const BASELINE_WAIT: Duration = Duration::from_secs(HOUR);
/// 暂存满这么久就列出并重拉。
pub const STAGE_NOTICE_LIST: Duration = Duration::from_secs(HOUR);
/// 暂存满这么久就在设置页提示。
pub const STAGE_NOTICE_SETTINGS: Duration = Duration::from_secs(7 * DAY);
pub const CLAIM_LEASE: Duration = Duration::from_secs(10 * MINUTE);
pub const CLAIM_TIMEOUT: Duration = Duration::from_secs(3);
pub const CLAIM_RETRIES: u32 = 2;
pub const ONLINE_WINDOW: Duration = Duration::from_secs(60);
pub const UPLOAD_DEBOUNCE: Duration = Duration::from_millis(1_500);
pub const POLL_LONG: Duration = Duration::from_secs(25);
pub const POLL: Duration = Duration::from_secs(4);
pub const DEVICE_DOC_EVERY: Duration = Duration::from_secs(5 * MINUTE);
/// 设备文档在这个窗口内更新过就算在线。
pub const DEVICE_ONLINE_WINDOW: Duration = Duration::from_secs(7 * MINUTE);
pub const CLOCK_SAMPLES: usize = 5;
pub const CLOCK_SAMPLE_MAX_SKEW: Duration = Duration::from_secs(365 * DAY);
pub const CLOCK_SWITCH: Duration = Duration::from_secs(2 * MINUTE);
pub const CLOCK_SAMPLE_TTL: Duration = Duration::from_secs(DAY);
pub const CLOCK_ANOMALY: Duration = Duration::from_secs(HOUR);
/// 500 MB。
pub const QUOTA_DEFAULT: u64 = 524_288_000;
/// 用量百分比。
pub const CLEAN_START: u32 = 70;
pub const CLEAN_STOP: u32 = 60;
pub const MAINT_RESERVE_BYTES: usize = 6 * MIB;
pub const MAINT_RESERVE_DOCS: usize = 50;
pub const T_STEP: Duration = Duration::from_secs(30 * DAY);
pub const QUOTA_RETRY: Duration = Duration::from_secs(10 * MINUTE);
/// `submit_with` 专用预算（§6.8 安装检查点）。
pub const INSTALL_BUDGET: Duration = Duration::from_secs(60);
pub const REKEY_CATCHUP: Duration = Duration::from_secs(2 * MINUTE);
/// `submit_with` 专用预算（§6.15）。
pub const REBUILD_BUDGET: Duration = Duration::from_secs(60);
pub const REKEY_OLD_KEEP: Duration = Duration::from_secs(30 * DAY);
pub const B_MAX_REFS: usize = 256;
/// 配对码显示后自动遮住。
pub const MASK_AFTER: Duration = Duration::from_secs(10 * MINUTE);

// ---- 由上表推出、正文里写明的值（不在 §1 表里） ----

/// 信封 v2 的片数上限：`OBJECT_MAX_PLAINTEXT` 封装后不超过 48 片（§5.1），分片序号 1～47（§2.8）。
pub const MAX_PARTS_V2: usize = 48;
/// 设备文档 `want` 最多这么多条（§5.4）。
pub const DEVICE_WANT_MAX: usize = 100;
/// 名册里机器名的长度（UTF-16 码元，§5.3）。
pub const MACHINE_NAME_MAX: usize = 32;
/// 中继单文档 `data` 的上限（`apps/relay/src/limits.ts` 的 `maxDataBytes`）。
pub const RELAY_DATA_MAX: usize = 256 * KIB;
