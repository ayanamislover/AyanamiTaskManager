# 密钥库规格（vault v1）

状态：WI-00（ATM-T-1264）r6 修订，待评审（评审与回应：`output/peer-ATM-T-1264-r1.md` / `-r1-response.md`，`-r2.md` / `-r2-response.md`，`-r3.md` / `-r3-response.md`，`-r4.md` / `-r4-response.md`，`-r5.md` / `-r5-response.md`）。设计依据是 [ADR-020](./adr/ADR-020-secrets-vault.md)（r4 已通过评审）；后续各 WI 照本文写代码、写测试。本文把 ADR 精确到可以实现，**不改变 ADR「已定」里的任何决定**；与 ADR 文字不一致的地方以本文为准，差异列在 §11。

同步相关的编码一律引用 [多台电脑同步协议规格](./multi-device-sync.md)（下称「同步规格」）。**引用固定在 `multi-device` 分支 `0b82875c` 的同步规格定稿**（r8 APPROVED；本轮逐节核对过被引用的条文）；同步规格以后改了被引用的条文，本文跟着改一次版本号，不按「节名不变取最新」浮动。本文不另写一套：HLC 与它的分配公共入口（同步规格 §2.3、§2.3.1）、物理时间（§2.4）、机器号（§2.1）、规范化 JSON 与摘要（§2.6）、文档键前缀 `<D>`（§2.8）、哈希名的算法（§2.9）、密钥与信封 v2（§5.1）、上传与读取（§6.10）、协议等级与按功能抬等级（§6.17、§6.17.1）、换钥流程（§6.15）。本版没有待对齐的点；同步规格再改动被引用的条文时，本文改一次引用版本。

`native/` 指 `apps/desktop/native/`，行号对应本分支 `ayanamislover/secrets-vault`。§9 的向量在仓库里有机器可读文件与独立验证脚本（§9.0）。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「本机条目」指只在这台电脑上的条目；「同步条目」指参与 ADR-020 §5 同步的条目。「成员」指已批准使用同步密钥的电脑。
- 字节串在文中写成小写 hex；`b64url` 是 RFC 4648 §5 的 base64url **不带补位**；`b32c` 见 §2.5。
- 时间：本机库里的时间列沿用现有写法（RFC 3339 UTC 字符串，与 `0001_schema_v1.sql` 一致）；线上的时间是 Unix 毫秒整数；文中「天、小时」按本机单调时钟计算时长。
- JSON：参与摘要或 MAC 的 JSON 一律按同步规格 §2.6 规范化（JCS）；其余 JSON 只要求能被解析。密钥库云端文档里出现不认识的 `v` 或字段时**不接受、也不覆盖**，按 §4.5.1 的版本处理表停下来等升级（与同步规格「保留在 `x`」不同，理由见 §4.5.1）。

## 1. 常量总表

实现必须把下表定义成一个模块里的常量（Rust：`vault/src/limits.rs`，新 crate `atm-vault`，见 §10），测试引用常量而不是写死数字。所有「大小」按**明文字节**定义。

| 名称                                      | 值                                   | 用在哪                                                             |
| ----------------------------------------- | ------------------------------------ | ------------------------------------------------------------------ |
| `VAULT_FORMAT`                            | 1                                    | 全部文档与 AAD 的版本                                              |
| `KEYRING_FILE`                            | `<数据目录>/vault/keyring.dpapi`     | §3.2                                                               |
| `KEYRING_ENTROPY`                         | `AyanamiTaskManager/secret-vault/v1` | §3.2                                                               |
| `RUN_DIR`                                 | `<数据目录>/vault/run/`              | §6.7                                                               |
| `ENV_MAX`                                 | 65,536 字节，UTF-8，无 NUL           | `env` 值                                                           |
| `FILE_MAX`                                | 2,097,152 字节（2 MiB）              | `file` 值                                                          |
| `NAME_MAX`                                | 128 个字符，`[A-Za-z0-9_.-]`         | 条目名                                                             |
| `NOTE_MAX`                                | 2,048 字节 UTF-8                     | 备注                                                               |
| `ITEMS_LOCAL_MAX`                         | 1,000                                | 本机未删除条目数                                                   |
| `SYNC_ITEMS_MAX`                          | 500                                  | 同步条目数（`mode = SYNCED`）                                      |
| `SYNC_BYTES_MAX`                          | 33,554,432 字节（32 MiB）            | 同步条目值的字节和                                                 |
| `TOMB_SOFT_MAX`                           | 10,000                               | 没有本机值的同步行（墓碑与脱离标记，§3.1 的 `vault_sync`；软上限） |
| `TOMB_PURGE_AGE`                          | 365 天                               | 超过才清                                                           |
| `HISTORY_KEEP`                            | 30 天                                | `vault_item_history`                                               |
| `HISTORY_BYTES_MAX`                       | 67,108,864 字节（64 MiB）            | `vault_item_history` 密文字节和                                    |
| `AUDIT_KEEP`                              | 365 天或 20,000 条，先到为准         | `vault_audit`                                                      |
| `REQUEST_PENDING_MAX`                     | 5（每项目）                          | §5.3                                                               |
| `REQUEST_TTL`                             | 7 天                                 | §5.3                                                               |
| `GRANT_NAME`                              | 1～64 个字符，`[a-z0-9][a-z0-9_-]*`  | 授权命令名                                                         |
| `ARGV_MAX`                                | 64 项，每项 ≤ 4,096 字节             | 固定参数                                                           |
| `EXTRA_ARGS_MAX`                          | 32 项，每项 ≤ 4,096 字节             | 追加参数                                                           |
| `BINDINGS_MAX`                            | 32                                   | 一条授权绑定的条目                                                 |
| `PLAIN_ENV_MAX`                           | 32 个变量，每个值 ≤ 4,096 字节       | 普通环境变量                                                       |
| `ENV_NAME`                                | `[A-Za-z_][A-Za-z0-9_]{0,127}`       | 变量名                                                             |
| `TIMEOUT_DEFAULT` / `TIMEOUT_MAX`         | 600 秒 / 7,200 秒                    | §6.7                                                               |
| `RUN_CONCURRENCY`                         | 4（每台电脑）                        | §6.7                                                               |
| `CONFIRM_WAIT`                            | 10 分钟                              | 「每次确认」                                                       |
| `PIPE_GRACE`                              | 5 秒                                 | 主进程退出后等后代释放管道                                         |
| `OUTPUT_RING`                             | 262,144 字节（256 KiB）              | 每个运行的输出缓冲                                                 |
| `OUTPUT_CHUNK`                            | 8,192 字节                           | MCP 一次返回的最大输出                                             |
| `WAIT_MAX`                                | 50 秒                                | MCP 一次调用最长等待                                               |
| `OUTPUT_KEEP`                             | 10 分钟                              | 运行结束后输出缓冲的保留时长                                       |
| `LINE_MAX`                                | 65,536 字节                          | 遮罩之后的单行上限（§6.8）                                         |
| `MASK_MIN`                                | 6 字节                               | 遮罩：编码形式与行片段的最短长度                                   |
| `GUARD_FULL_MIN`                          | 8 字节                               | 写入防线：完整值                                                   |
| `GUARD_LINE_MIN`                          | 16 字节                              | 写入防线：行片段                                                   |
| `GUARD_BYTES_MAX`                         | 4,194,304 字节（4 MiB）              | 写入防线模式总字节                                                 |
| `GUARD_PATTERNS_MAX`                      | 20,000                               | 写入防线模式数                                                     |
| `GUARD_OLD_KEEP`                          | 24 小时                              | 旧值留在匹配器里的时长                                             |
| `REVEAL_SECONDS`                          | 30 秒                                | 界面显示后自动遮回                                                 |
| `CLIPBOARD_CLEAR`                         | 30 秒                                | 剪贴板清除                                                         |
| `BODY_GC`                                 | 7 天                                 | 云端旧正文回收                                                     |
| `MEMBERS_MAX`                             | 64                                   | 清单 `members`（未撤销的成员）                                     |
| `REVOKED_MAX`                             | 256                                  | 清单 `revoked`；超出时去掉 `at` 最早的                             |
| `CHANGE_CLAIM_TTL`                        | 1 小时                               | 换纪元占位满这个时长后允许用户手动取消（不自动取消，§6.6）         |
| `JOIN_TTL`                                | 30 分钟                              | 加入申请有效期                                                     |
| `HINT_NAMES_MAX`                          | 8                                    | begin 回执提示里的命令名                                           |
| `KEY_BYTES` / `NONCE_BYTES` / `TAG_BYTES` | 32 / 12 / 16                         | §4                                                                 |
| `SAS_BITS`                                | 128                                  | §4.7                                                               |
| `RECOVERY_PREFIX`                         | `atmv1:`                             | §4.8                                                               |

## 2. 标识与编码

### 2.1 引自同步规格的部分

| 东西                                             | 规则                                                                     | 出处                               |
| ------------------------------------------------ | ------------------------------------------------------------------------ | ---------------------------------- |
| `hlc`                                            | 64 位，高 48 位毫秒、低 16 位计数；16 位小写 hex；分配与吸收只经公共入口 | 同步规格 §2.3、§2.3.1、§2.4        |
| `site`                                           | 机器号 0～`MAX_SITE`（9,999）；8 位小写 hex                              | 同步规格 §2.1、§1                  |
| JCS                                              | RFC 8785                                                                 | 同步规格 §2.6                      |
| `<D>`                                            | `atm2/<spaceId>`；键字符集 `^[A-Za-z0-9_./-]{1,200}$`                    | 同步规格 §2.8                      |
| `names` 钥与哈希名算法                           | `HMAC-SHA256(names, 输入)` 取 hex 前若干位                               | 同步规格 §2.9、§5.1                |
| 外层信封                                         | 信封 v2，AAD = 逻辑键 UTF-8；可变文档单片、不可变对象 ≤ 48 片            | 同步规格 §5.1                      |
| `MUTABLE_MAX_PLAINTEXT` / `OBJECT_MAX_PLAINTEXT` | 114,688 / 4,194,304 字节                                                 | 同步规格 §1                        |
| CAS 0 遇 409                                     | 解密后逐字节比较，相同算成功                                             | 同步规格 §5.1、§6.10，ADR-019 §7.1 |

**HLC**（同步规格 §2.3.1）：密钥库**不得**直接读写 `sync_space.hlc`，只调用同步规格的两个公共入口：

- 本机写事务（§6.1）要版本号时调用 `sync::tx_hlc(tx)`。同一个 SQLite 写事务里只分配一次，与 flush、`touch` 等写者共用同一个值；所以一次批量导入（§6.12）在一个事务里写多个条目时，这些条目的 `vrev` 共用同一个 `hlc`，靠各自的 `wid` 区分。返回 `None`（本机没加入机器空间）时密钥库不分配 `vrev`，这次写入不能产生同步状态（界面上「同步」不可选）。
- 把别的电脑的版本写进本机（§6.2 接收、§6.5 保留方重建）时，在同一个事务里调用一次 `sync::absorb_hlc(tx, h)`，`h` 是这个事务写进本机的全部远端 `vrev` 里最大的 `hlc`。这些事务不调用 `tx_hlc`（同步规格的 `SYNC_HLC_ORDER` 守卫会抓违反者）。
- 同一个事务不得既吸收又分配（同步规格 §2.3.1 的 `SYNC_HLC_ORDER`）。换纪元的补发（§6.6）两者都不做：`vrev` 原样不变。

### 2.2 长度前缀编码 `lp`

AAD、HKDF 的 salt/info、MAC 输入、核对码输入都用同一种编码，保证无歧义：

```text
lp(f1, f2, …, fn) = u32be(len(f1)) ‖ f1 ‖ u32be(len(f2)) ‖ f2 ‖ … ‖ u32be(len(fn)) ‖ fn
```

- 字符串字段取 UTF-8 字节；整数字段取**十进制 ASCII**，无前导零、无符号（`0` 写成 `30`）；公钥字段取 X25519 原始 32 字节；摘要、ID 等文中写成 hex 的，取 hex 字符串的 ASCII（不是解码后的字节）。
- 每个用法的字段顺序见 §4.3。不得省略空字段（空字段编码为 `00000000`）。

### 2.3 版本号 `vrev`

- `vrev = (hlc, site, wid)`，按三元组数值比较；`wid` 是每次写入取的 16 个系统随机字节。
- 编码：`<hlc 16 hex>.<site 8 hex>.<wid 32 hex>`，共 58 个字符，小写，定宽，字符串字典序与数值序相同。
- 不含任何内容摘要（ADR-020 §5.5）。诚实写入下 `vrev` 相同即同一次写入；`vrev` 相同而正文不同按 §6.2 的完整性错误处理。

### 2.4 其他标识

| 标识                                                    | 格式                                                     | 说明                                                         |
| ------------------------------------------------------- | -------------------------------------------------------- | ------------------------------------------------------------ |
| 条目 ID、授权 ID、申请 ID（本机）、运行 ID、使用记录 ID | 26 位 Crockford ULID（与现有 ID 同一生成器）             | 本机库主键                                                   |
| `vdid`                                                  | `vd` + hex(SHA-256(身份公钥)) 前 20 位，共 22 个字符     | 电脑的密钥库身份；只由公钥决定                               |
| 加入申请 ID `jid`                                       | 16 个系统随机字节的小写 hex（32 位）                     | `<D>/v/j/<jid>`（§4.5）                                      |
| `V`（条目的文档名）                                     | `HMAC-SHA256(names, "vault:" + 条目 ID)` 的 hex 前 20 位 | 与同步规格 §2.9 的 `E` 同一算法、不同前缀                    |
| 正文地址                                                | hex(SHA-256(`nonce ‖ 密文`)) 64 位                       | `<D>/v/c/<地址>`；密文含随机 nonce，所以每次写入的地址都不同 |

### 2.5 `b32c`

Crockford base32 字母表 `0123456789ABCDEFGHJKMNPQRSTVWXYZ`，按字节流从高位起每 5 位一个字符，末尾不足 5 位补 0 位；输出大写、不加补位。解码时先转大写，把 `O` 当 `0`、`I` `L` 当 `1`，去掉 `-` 与空白，然后要求长度正好。

## 3. 数据模型

### 3.1 迁移

分成两个迁移，各属一个阶段（ADR-020 §10：阶段 A 不依赖 ADR-019，可以先发）：

| 迁移                  | 表                                                                                                                                                                                                                  | 阶段       |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- |
| `<n>_vault_local.sql` | `vault_local`、`vault_items`、`vault_item_history`、`vault_grants`、`vault_requests`、`vault_runs`、`vault_audit`                                                                                                   | A（WI-01） |
| `<m>_vault_sync.sql`  | `vault_sync`、`vault_devices`、`vault_meta`、`vault_own_writes`、`vault_outbox`、`vault_rekey`、`vault_rekey_items`、`vault_epoch_change`、`vault_trust_basis`、`vault_trust`、`vault_body_gc`、`vault_purge_tasks` | B（WI-08） |

- 编号在合入 `main` 时取当时的下一个空号（`store/src/lib.rs:37` 的 `MIGRATIONS` 只能追加，已发布的文本不改）。`<m>` 必须大于同步迁移的号。同步迁移也是合入时取号（同步规格 §3：`NNNN_multi_device_sync.sql`），所以阶段 A 先合入时占 `0002`，不撞号。
- 两个迁移都只建表与索引，不改任何已有表；阶段 B 也不改阶段 A 的表。阶段 A 的 CHECK 枚举一开始就含阶段 B 要用的值（`mode` 的 `SYNCED`、`DETACHED`，历史的 `REKEY`、`RECONCILE`），阶段 A 的代码不产生这些值（WI-01 断言）。

```sql
-- ===== <n>_vault_local.sql（阶段 A）=====

-- 本机钥匙状态（单行）。keyring 里有哪几把 LK 不决定哪一把在用；在用的只看 lk_active（§3.2）。
CREATE TABLE vault_local (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  lk_active INTEGER NOT NULL,            -- 全部密文行都用这一版（§4.4 的不变量）
  version_seq INTEGER NOT NULL DEFAULT 0, -- 用户可见版本号的来源，只增（§6.1「版本号」）
  updated_at TEXT NOT NULL
);

-- 条目的本机值。只有本机持有值的条目才有一行；同步状态在 vault_sync（阶段 B），两者的关系见下面的不变量。
CREATE TABLE vault_items (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('env','file')),
  size INTEGER NOT NULL,                 -- 值的明文字节数
  binary INTEGER NOT NULL DEFAULT 0,     -- file 值不是合法 UTF-8 时为 1（不进写入防线）
  mode TEXT NOT NULL CHECK (mode IN ('LOCAL','SYNCED','DETACHED')),
  vrev TEXT,                             -- 这份值是哪个同步版本的内容；本机自己的值（LOCAL，或脱离后本机改过）为 NULL
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  version INTEGER NOT NULL,              -- 用户路由的乐观并发（§8.3）；取值规则见 §6.1「版本号」
  last_used_at TEXT,                     -- 写入防线装载顺序（§6.9）
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK (mode <> 'LOCAL' OR vrev IS NULL),
  CHECK (mode <> 'SYNCED' OR vrev IS NOT NULL)
);
CREATE INDEX ix_vault_items_name ON vault_items(name);

-- 被覆盖、被删除、换钥时未纳入的旧值。
CREATE TABLE vault_item_history (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,                 -- 不设外键：条目行可能已经不在
  name TEXT NOT NULL, kind TEXT NOT NULL,
  vrev TEXT,                             -- 这份值的同步版本（本机自己的值为 NULL）
  reason TEXT NOT NULL CHECK (reason IN ('OVERWRITTEN','DELETED','DETACHED_LOCAL','REKEY','RECONCILE')),
  source_site INTEGER,                   -- 覆盖它的版本的 site（提示用）
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  bytes INTEGER NOT NULL,                -- length(cipher)，容量统计用
  pinned INTEGER NOT NULL DEFAULT 0,     -- 换钥进行中被自有写入记录引用（§6.13）
  created_at TEXT NOT NULL, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_history_expiry ON vault_item_history(pinned, created_at);
CREATE INDEX ix_vault_history_item ON vault_item_history(item_id, vrev);

-- 授权命令。字段即 §6.10 的权限字段。
CREATE TABLE vault_grants (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED,
  name TEXT NOT NULL,
  program TEXT NOT NULL,                 -- 绝对路径（§6.11）
  interpreter TEXT,                      -- .cmd/.bat 时是系统目录下 cmd.exe 的绝对路径，否则 NULL
  argv_json TEXT NOT NULL,               -- JSON 字符串数组（不含程序本身）
  cwd_rel TEXT NOT NULL,                 -- 相对绑定路径，'.' 表示根
  allow_extra_args INTEGER NOT NULL,
  env_json TEXT NOT NULL,                -- 普通环境变量 {名: 值}
  bindings_json TEXT NOT NULL,           -- [{item, env, as: 'env'|'file'}]
  confirm_each INTEGER NOT NULL,
  session_id TEXT,                       -- 限定会话
  expires_at TEXT,
  timeout_s INTEGER NOT NULL,
  def_digest TEXT NOT NULL,              -- §6.10，随定义自动重算
  approved_digest TEXT,                  -- 用户批准时的 def_digest；NULL = 从未批准
  status TEXT NOT NULL CHECK (status IN ('ACTIVE','REVOKED')),
  from_request TEXT,                     -- 来自哪条申请
  version INTEGER NOT NULL,              -- 同上
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX ux_vault_grants_name ON vault_grants(project_id, name) WHERE status = 'ACTIVE';

-- Agent 的授权申请。
CREATE TABLE vault_requests (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) DEFERRABLE INITIALLY DEFERRED,
  session_id TEXT, agent_id TEXT,
  name TEXT NOT NULL, argv_json TEXT NOT NULL, cwd_rel TEXT NOT NULL,
  secrets_json TEXT NOT NULL,            -- 条目名数组（可以不存在）
  reason TEXT NOT NULL,                  -- ≤ 1,000 字符，过写入防线
  state TEXT NOT NULL CHECK (state IN ('PENDING','APPROVED','REJECTED','EXPIRED')),
  grant_id TEXT,
  created_at TEXT NOT NULL, decided_at TEXT, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_requests_pending ON vault_requests(project_id, state);

-- 运行。不存输出与追加参数。project_id 不设外键：项目永久删除后，目录还没清完的行要留下（§3.3）。
CREATE TABLE vault_runs (
  id TEXT PRIMARY KEY,
  grant_id TEXT NOT NULL, grant_digest TEXT NOT NULL,
  project_id TEXT NOT NULL, session_id TEXT, agent_id TEXT,
  state TEXT NOT NULL CHECK (state IN ('WAITING_USER','STARTING','RUNNING','EXITED','FAILED','TIMEOUT','CANCELLED','DENIED','INTERRUPTED')),
  fail_reason TEXT,                      -- §5.4
  dir_path TEXT,                         -- 私有目录（只在有 file 绑定时）
  dir_state TEXT NOT NULL CHECK (dir_state IN ('NONE','PLANNED','PRESENT','REMOVED','REMOVE_FAILED')),
  pid INTEGER, birth TEXT,               -- 出生标识，写法同派单（native/dispatch/src/process.rs）
  exit_code INTEGER, out_bytes INTEGER NOT NULL DEFAULT 0, extra_args INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, started_at TEXT, ended_at TEXT
);
CREATE INDEX ix_vault_runs_open ON vault_runs(state) WHERE state IN ('WAITING_USER','STARTING','RUNNING');
CREATE INDEX ix_vault_runs_dir ON vault_runs(dir_state) WHERE dir_state IN ('PLANNED','PRESENT','REMOVE_FAILED');
CREATE INDEX ix_vault_runs_project ON vault_runs(project_id, state);

-- 使用记录：只有允许字段（§6.14）。
CREATE TABLE vault_audit (
  id TEXT PRIMARY KEY, at TEXT NOT NULL,
  principal TEXT NOT NULL CHECK (principal IN ('USER','AGENT','SYSTEM')),
  agent_id TEXT, session_id TEXT,
  action TEXT NOT NULL,                  -- §6.14 的动作表
  item_ids_json TEXT NOT NULL DEFAULT '[]',
  grant_id TEXT, grant_digest TEXT, run_id TEXT,
  extra_args INTEGER, result TEXT NOT NULL
);
CREATE INDEX ix_vault_audit_at ON vault_audit(at);

-- ===== <m>_vault_sync.sql（阶段 B）=====

-- 同步状态：本机已接受的每个同步条目的最高版本（高水位，回放防线）。
-- 有这一行不一定有本机值：墓碑、脱离标记、首次收到就是 deleted/detached 的条目都只有这一行。
CREATE TABLE vault_sync (
  item_id TEXT PRIMARY KEY,              -- 不设外键：没有本机值时 vault_items 里没有这一行
  vrev TEXT NOT NULL,
  s TEXT NOT NULL CHECK (s IN ('active','deleted','detached')),
  updated_at TEXT NOT NULL               -- 最近一次改这一行的时间（墓碑清理按它，§6.13）
);
CREATE INDEX ix_vault_sync_tomb ON vault_sync(s, updated_at) WHERE s <> 'active';

-- 本机所知的成员。
CREATE TABLE vault_devices (
  vdid TEXT PRIMARY KEY, pk BLOB NOT NULL, name TEXT NOT NULL,
  site INTEGER NOT NULL,                 -- 这台电脑在机器空间里的机器号（同步规格 §2.1，永不复用）；撤销时据此找到被撤销的成员
  trust TEXT NOT NULL CHECK (trust IN ('SELF','DIRECT','MANIFEST')),
  approved_by TEXT, via TEXT NOT NULL CHECK (via IN ('ANCHOR','SAS','RECOVERY')),
  joined_at TEXT NOT NULL, revoked_at TEXT
);

-- 单行状态。epoch 是本机在用的纪元：keyring 里有哪几把 VK 不决定在用哪一把（§3.2）。
CREATE TABLE vault_meta (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  sstate TEXT NOT NULL CHECK (sstate IN ('OFF','JOINING','ACTIVE','REKEYING')),
  space_id TEXT, epoch INTEGER, manifest_ver INTEGER NOT NULL DEFAULT 0,
  jid TEXT, join_expires_at TEXT,
  join_via TEXT CHECK (join_via IN ('ANCHOR','SAS','RECOVERY')), -- JOINING 时是哪一种（§6.4），其余为 NULL
  rpk BLOB, rv INTEGER,                  -- 当前恢复公钥与版本
  rauth_pending INTEGER NOT NULL DEFAULT 0, -- 换空间后还没有 K_rauth(S)（§6.6）
  vk_fp TEXT,                            -- 在用 VK 的指纹（§3.2）；JOINING 时是加入或建锚途中已落盘的 VK；OFF 时是停用的引用或 NULL（§5.5）
  rauth_fp TEXT,                         -- 在用 K_rauth 的指纹；没有时为 NULL
  lk_rotate_rv INTEGER,                  -- 采用新纪元后待做的 LK 轮换（目标 rv）；做完置 NULL（§6.6）
  recovery_checked_json TEXT,            -- 本机核对过的恢复封装：JCS {space, e, rv, vk_fp, doc}（doc = 那份 v/r 外层明文的 SHA-256 hex，§6.6）
  lk_wrap_json TEXT,                     -- 本机 LK 的恢复封装（§4.6），随整库备份
  updated_at TEXT NOT NULL,
  CHECK (sstate = 'OFF' OR space_id IS NOT NULL),
  CHECK ((sstate = 'JOINING') = (join_via IS NOT NULL)),
  CHECK (sstate NOT IN ('ACTIVE','REKEYING') OR (epoch IS NOT NULL AND vk_fp IS NOT NULL))
);

-- 每个条目本机最近一次自有写入（ADR-020 §5.7）。
CREATE TABLE vault_own_writes (
  item_id TEXT PRIMARY KEY,
  vrev TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('active','deleted','detached')),
  history_id TEXT,                       -- active 且本机值已不是这一版时，这一版所在的历史行
  uploaded INTEGER NOT NULL DEFAULT 0
);

-- 待上传的文档。外层明文一次生成、原样重传（§6.3）。
CREATE TABLE vault_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  doc_key TEXT NOT NULL,                 -- 不含 <D> 的逻辑键，如 v/i/<V>
  space_id TEXT NOT NULL, e INTEGER NOT NULL,
  mutable INTEGER NOT NULL,              -- 1：按修订号 CAS；0：CAS 0
  plaintext BLOB NOT NULL,               -- 外层信封里的明文（§4.5 的 JSON）
  item_id TEXT, vrev TEXT,
  body_addr TEXT,                        -- 指针文档引用的、本机刚写的正文地址（§6.3 的孤儿回收）
  cid TEXT,                              -- 属于哪次换纪元（§6.6）；普通文档为 NULL
  state TEXT NOT NULL CHECK (state IN ('PENDING','DONE','VOID')),
  created_at TEXT NOT NULL
);
CREATE INDEX ix_vault_outbox_pending ON vault_outbox(state, seq);

-- 撤销换空间（§6.5）。
CREATE TABLE vault_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINER')),
  step TEXT NOT NULL,
  old_space TEXT NOT NULL, new_space TEXT,
  new_vk_fp TEXT,                        -- 新空间 VK'_0 的指纹：发布任何新空间文档之前登记（§6.5），之后沿用
  new_rauth_fp TEXT,                     -- 发起方：撤销时输入了恢复码才有，K_rauth(S') 的指纹
  created_at TEXT NOT NULL,
  CHECK (new_vk_fp IS NOT NULL OR new_rauth_fp IS NULL)
);
-- 发起方冻结时的 BV 快照：每个可发布的同步行一份；只有 active 带正文。
CREATE TABLE vault_rekey_items (
  id TEXT PRIMARY KEY, r TEXT NOT NULL,
  s TEXT NOT NULL CHECK (s IN ('active','deleted','detached')),
  name TEXT, kind TEXT, lk_ver INTEGER, nonce BLOB, cipher BLOB,
  CHECK ((s = 'active') = (cipher IS NOT NULL)),
  CHECK ((s = 'active') = (name IS NOT NULL AND kind IS NOT NULL AND lk_ver IS NOT NULL AND nonce IS NOT NULL))
);

-- 同空间换纪元（更换恢复码，§6.6）。只有发起这次更换的电脑有这一行。
CREATE TABLE vault_epoch_change (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  kind TEXT NOT NULL CHECK (kind IN ('CREATE','INPUT','CHANGE')), -- 首次生成 / 补输入 / 更换（§6.6）
  cid TEXT NOT NULL,                     -- 这次操作的 ID：16 个系统随机字节的 hex
  space_id TEXT NOT NULL,
  from_e INTEGER NOT NULL, to_e INTEGER NOT NULL,
  rv INTEGER NOT NULL, rpk BLOB NOT NULL,
  vk_fp TEXT,                            -- 本次准备的 VK_t 的指纹（CHANGE）；CREATE 为 NULL
  rauth_fp TEXT NOT NULL,                -- 本次准备的 K_rauth 的指纹
  step TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK ((kind IN ('CREATE','INPUT') AND to_e = from_e AND vk_fp IS NULL AND step IN ('PREPARED','META_DONE'))
      OR (kind = 'CHANGE' AND to_e > from_e AND vk_fp IS NOT NULL AND step IN ('PREPARED','CLAIMED','WRAPPED','SWITCHED')))
);

-- 判定上下文里的受信成员（§6.0.1）。JOIN：加入途中，发布之前写入；REKEY：撤销换空间，使用任何新空间封装之前写入。
CREATE TABLE vault_trust_basis (
  scope TEXT PRIMARY KEY CHECK (scope IN ('JOIN','REKEY')),
  space_id TEXT,                         -- 这份依据属于哪个空间；REKEY 是新空间 S'，发起方冻结时还不知道，建新空间时填
  epoch INTEGER, ver INTEGER,            -- JOIN：已认证、经用户确认的那份清单的外层 e 与 ver；REKEY：NULL
  created_at TEXT NOT NULL
);
CREATE TABLE vault_trust (
  scope TEXT NOT NULL REFERENCES vault_trust_basis(scope) DEFERRABLE INITIALLY DEFERRED,
  vdid TEXT NOT NULL, pk BLOB NOT NULL,
  site INTEGER,                          -- REKEY 必填（按它判断保留与撤销）；SAS 加入时批准方的 site 在认证清单之前未知
  role TEXT NOT NULL CHECK (role IN ('TRUSTED','REVOKED')),
  PRIMARY KEY (scope, vdid),
  CHECK (scope = 'JOIN' OR site IS NOT NULL)
);

-- 待回收的云端正文（§6.3）。只记本机写过的。
CREATE TABLE vault_body_gc (
  addr TEXT PRIMARY KEY, space_id TEXT NOT NULL, queued_at TEXT NOT NULL
);

-- 墓碑清理的云端删除任务（§6.13）：带着要删的那一份的完整身份。
CREATE TABLE vault_purge_tasks (
  item_id TEXT PRIMARY KEY,
  space_id TEXT NOT NULL, vrev TEXT NOT NULL,
  s TEXT NOT NULL CHECK (s IN ('deleted','detached')),
  next_try_at TEXT NOT NULL,
  created_at TEXT NOT NULL
);
```

**同步状态与本机值的关系**（不变量；WI-01、WI-09 在每个写事务末尾的调试断言与属性测试里检查）：

| 编号 | 不变量                                                                                                                            |
| ---- | --------------------------------------------------------------------------------------------------------------------------------- |
| I1   | `mode = LOCAL` ⇒ 没有 `vault_sync` 行（从未同步过）                                                                               |
| I2   | `mode = SYNCED` ⇒ `vault_sync.s = active` 且 `vault_sync.vrev = vault_items.vrev`                                                 |
| I3   | `vault_sync.s = deleted` ⇒ 没有 `vault_items` 行（墓碑）                                                                          |
| I4   | `vault_sync.s = detached` ⇒ 没有 `vault_items` 行（脱离标记；本机没有或已删掉私有副本），或 `mode = DETACHED`（本机保留私有副本） |
| I5   | `vault_sync.s = active` 而 `mode = DETACHED`：只在密钥库同步不是 `ACTIVE` 时产生（关闭同步，§5.5；或关闭期间恢复历史，§8.3）      |
| I6   | `vault_items`、`vault_item_history`、`vault_rekey_items` 的全部密文行 `lk_ver = vault_local.lk_active`（§4.4）                    |

- 「脱离后本机改过」= `mode = DETACHED` 且 `vault_items.vrev IS NULL`（原 `local_dirty`）。
- 正文可得性：版本 `r` 的 `active` 正文在本机，当且仅当有 `vault_items.vrev = r` 的行，或有 `vault_item_history.vrev = r` 的行（取最新一条）。§6.5、§6.6 用这条判断，不可得的不发布。

### 3.2 `keyring.dpapi`

- 文件 = `CryptProtectData(明文, entropy = KEYRING_ENTROPY, 无提示, CRYPTPROTECT_UI_FORBIDDEN)` 的输出原样字节。DPAPI 入口改成显式传 entropy（`native/sync/src/dpapi.rs:7` 目前写死同步的 entropy，WI-01 改成参数；同步那一处传原值，密文不变）。
- 明文是 JCS 的 JSON：

```json
{
  "v": 1,
  "lk": [{ "ver": 1, "key": "<b64url 32 字节>" }],
  "id": { "sk": "<b64url 32 字节>", "pk": "<b64url 32 字节>" },
  "vk": [{ "space": "<spaceId>", "e": 0, "key": "<b64url 32 字节>" }],
  "rauth": [{ "space": "<spaceId>", "rv": 1, "key": "<b64url 32 字节>" }]
}
```

- **keyring 只是钥匙仓库，不决定哪一把在用**。库按下面的引用选钥匙；keyring 里没被引用的钥匙不得用来加密，也不得因为版本号大就被当成在用的：
  - LK：`vault_local.lk_active`（按 `ver`）。
  - VK：`vault_meta.vk_fp`；`rauth`：`vault_meta.rauth_fp`。**指纹** `fp(key) = hex(SHA-256(lp("atm-vault-fp/v1", key)))` 的前 32 位（128 位；对 32 字节随机钥匙不泄露可用信息，§9.2 有向量）。按指纹选，所以同一 `(space, rv)` 下即使暂时有两把不同的钥匙（一把是被放弃的准备钥匙），也不会选错。
  - 进行中的恢复码操作准备的钥匙：`vault_epoch_change.vk_fp`、`rauth_fp`。
  - 进行中的撤销换空间准备的新空间钥匙：`vault_rekey.new_vk_fp`、`new_rauth_fp`（§6.5）。
- `lk`：保留全部版本（同一台电脑恢复旧备份要用旧 LK）。新版本号 = keyring 里已有的最大 `ver` + 1（未激活的也算，版本号永不复用）。
- `id`：密钥库身份，打开同步时生成；没打开过、或用恢复码打开备份之后为 `null`。
- `vk`、`rauth`：**保留集合** = 被 `vault_meta`、`vault_epoch_change`、`vault_rekey` 三处任一指纹引用的。宿主启动时（库打开之后）删除不在保留集合里的 `vk`、`rauth`；激活、放弃、清掉停用引用（§5.5）的事务提交后也立即删。保留集合（钥匙留不留）与下面的启动检查（缺了算不算不可用）是两条独立的规则。
- **登记先于发布**：任何流程在把一把新 VK 或 `K_rauth` 用到云端文档里（加密、封装、MAC、写进清单）之前，必须先在一个写事务里把它的指纹登记进上面三处之一；登记之后重试一律沿用，直到这个流程提交（指纹转到 `vault_meta`）或确认放弃。没登记就崩溃的钥匙从未被用过，启动时删除无害。各流程的登记点：建锚、加入、用恢复码加入记 `vault_meta.vk_fp`/`rauth_fp`（`JOINING` 期间，`join_via` 区分，§6.4、§6.6）；首次生成、补输入、更换恢复码记 `vault_epoch_change`（`kind` 区分，§6.6）；撤销换空间记 `vault_rekey`（§6.5）。
- 写入：写 `keyring.dpapi.<pid>.tmp`，`FlushFileBuffers`，再 `MoveFileExW(…, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`；目录与文件设仅当前用户 + SYSTEM 的受保护 ACL（`D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;<用户 SID>)`，目录带继承标志，文件不带）。
- 打开时自检：对 16 个随机字节做一次 protect→unprotect 往返，且密文里不含这 16 个字节；失败 → 整个密钥库 `VAULT_UNAVAILABLE`。文件存在但解不开（换了 Windows 用户或电脑）→ 同样不可用，界面提示「用恢复码打开」（§6.6）。打开时还按 `vault_meta.sstate` 检查被引用的钥匙都在 keyring 里，缺任何一把 → `VAULT_UNAVAILABLE`（诊断写明缺哪一类，不写钥匙）：

  | `sstate`                        | 必须在 keyring 里                                                                                                           |
  | ------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
  | `OFF`（含没有 `vault_meta` 行） | `lk_active`                                                                                                                 |
  | `JOINING`                       | `lk_active`、`id`；`vk_fp` 非空时它指向的 VK                                                                                |
  | `ACTIVE`、`REKEYING`            | `lk_active`、`id`、`vk_fp` 指向的 VK；`rauth_fp` 非空时它指向的 `K_rauth`；`vault_epoch_change`、`vault_rekey` 里登记的钥匙 |

- **与库的一致性**（两步：落盘、激活）：
  1. 落盘：新钥匙先写进 keyring（上面的原子替换），此时库还不引用它。
  2. 激活：一个库事务把引用改成新钥匙（`lk_active`；`epoch` 与 `vk_fp`；`rv` 与 `rauth_fp`），LK 的激活还要在同一事务里把用旧钥匙的密文全部换掉（§4.4）。
  - 第 2 步失败或崩溃：库仍引用旧钥匙，keyring 里多出一把未被引用的。**LK**：同一个操作重试时生成新钥匙（版本号再加一），不沿用那一把（LK 从不离开本机，换一把没有代价）。**VK 与 `K_rauth`**：只要已经登记进上面三处之一，就可能已经发布出去（成员封装、恢复封装、清单的 `rauth`、用它加密的清单），**不得**换新的；重试一律沿用登记的那一把，直到按 §6.0 的判定这次操作提交或放弃。没登记进去就崩溃的，启动时当作没被引用删除。
  - 反过来的顺序不得出现（库里引用了 keyring 里没有的钥匙）。

### 3.3 不进的路径

这些表**不得**被下列路径读写，各有守卫（ADR-020 §2.2）：

| 路径                                   | 规则                                                                     | 守卫                                                                  |
| -------------------------------------- | ------------------------------------------------------------------------ | --------------------------------------------------------------------- |
| `events`、`global_feed`、`search_docs` | 密钥库服务不调用 `store/src/events.rs`、`store/src/search.rs` 的写入函数 | 扫描 `vault` 模块与 `service/src/vault/` 的调用                       |
| 项目导出                               | 最终包里每张 `vault_*` 表零行（`package.rs:372` 建库会带空表）           | 从有密钥库数据的源库导出，枚举包里全部 `vault_*` 表；阳性对照复制一行 |
| 按范围恢复                             | `restore.rs:33` 的 `PROJECT_TABLES` 与知识恢复的表清单不含 `vault_`      | 静态断言                                                              |
| ADR-019 账本捕获                       | 同步规格 §3.3 的触发器生成器的表清单不含 `vault_`                        | 静态断言 + 开同步后改条目，发件表无记录                               |
| 项目永久删除                           | 见下                                                                     | purge 用例：三张表无残留；有活动运行时拒绝；`REMOVE_FAILED` 行保留    |
| settings 表、`daemon.json`、状态接口   | 不含任何钥匙或值                                                         | 沿用 `native/sync/tests/connector.rs:139`、`:162` 的写法              |

**项目永久删除**（`store/src/purge.rs`，写法与现有一致：逐表 `DELETE`，库里不用 `ON DELETE CASCADE`）：

- 项目进回收站之后，§5.2 第 8 条拒绝新运行（`purge.rs:413` 要求先进回收站，所以永久删除时不会再有新运行进来）。
- 永久删除事务里，与 `dispatch_runs` 的检查（`purge.rs:420`、`:506-515`）并列：该项目有 `vault_runs.state ∈ {WAITING_USER, STARTING, RUNNING}` → 拒绝（新错误 `PurgeError::ActiveVaultRun`，界面提示「先取消正在运行的授权命令」，取消走 §6.7）。
- 同一事务删除该项目的 `vault_grants`、`vault_requests`，以及 `dir_state ∈ {NONE, REMOVED}` 的 `vault_runs`。`dir_state ∈ {PLANNED, PRESENT, REMOVE_FAILED}` 的运行行**保留**（`project_id` 不设外键，项目没了也能留），继续由宿主启动回收与 §6.13 的每小时重试负责删目录，删掉之后按 §6.13 删行。
- 条目不属于项目，不动。

## 4. 加密格式

### 4.1 密钥与派生

全部 HKDF 都是 HKDF-SHA256，输出 32 字节；`salt`、`info` 是字符串时取 UTF-8。

| 钥                                     | 输入                       | salt                                  | info                            |
| -------------------------------------- | -------------------------- | ------------------------------------- | ------------------------------- |
| 本机条目钥 `K_local`                   | LK                         | `atm-vault-local/v1`                  | `item`                          |
| 同步子钥 `K_item` / `K_ptr` / `K_meta` | VK_e                       | `lp("atm-vault-sync/v1", spaceId, e)` | `item` / `ptr` / `meta`         |
| 封装钥 `K_wrap`                        | X25519 共享秘密（32 字节） | `atm-vault-wrap/v1`                   | 该封装的 AAD 字节（§4.3）       |
| 恢复私钥 `rsk`                         | R（32 字节）               | `atm-vault-recovery/v1`               | `x25519`                        |
| 恢复认证钥 `K_rauth(S)`                | R                          | `atm-vault-rauth/v1`                  | spaceId `S`（24 位 hex 字符串） |

- LK、VK、身份私钥、R、`wid`、`jid`、nonce、临时私钥：一律取系统随机源（同 `sync-protocol/src/crypto.rs` 的 `random_bytes`），取不到就拒绝这次操作，不退回别的来源。
- X25519 私钥按 RFC 7748 使用（钳位由 X25519 函数完成，存的是原始 32 字节）。共享秘密全零（对方给的是低阶点）→ 拒绝。
- `names` 钥按同步规格 §5.1 由空间密钥派生，只用来算 `V`（§2.4）。

### 4.2 AEAD

- AES-256-GCM，nonce 12 字节（系统随机，每次加密新取），tag 16 字节。
- **密封值** `sealed = nonce ‖ ciphertext ‖ tag`。库里拆成 `nonce` 与 `cipher`（= `ciphertext ‖ tag`）两列；线上 JSON 用 `n` = b64url(nonce)、`c` = b64url(ciphertext ‖ tag)。
- 解密先取 AAD（§4.3，全部字段解密前可得）。认证失败按 §6.0 记为 `Unknown(CORRUPT)`（不是「没有这份文档」）：不改本机任何状态，不报给 Agent，只记诊断。

### 4.3 AAD 与 MAC 的字节编码

都是 `lp(…)`（§2.2）。第一个字段是标签，标签里带格式版本。

| 用途          | 字段（按顺序）                                                                    | 解密前从哪来                             |
| ------------- | --------------------------------------------------------------------------------- | ---------------------------------------- |
| 本机条目      | `"vault-local-item/1"`, 条目 ID, `lk_ver`, `kind`                                 | 库里同一行                               |
| 指针          | `"vault-ptr/1"`, spaceId, e, `"v/i/" + V`                                         | 文档键与外层明文的 `e`                   |
| 清单          | `"vault-meta/1"`, spaceId, e, `"v/m"`                                             | 同上                                     |
| 正文          | `"vault-item/1"`, spaceId, e, 条目 ID, `vrev`                                     | 条目 ID 与 `vrev` 取自**已认证**的指针   |
| 成员封装      | `"vault-wrap-member/1"`, spaceId, e, 发送方公钥, 接收方公钥                       | 发送方公钥在封装文档明文里；接收方是自己 |
| VK 的恢复封装 | `"vault-wrap-recovery-vk/1"`, spaceId, e, `rv`, 临时公钥, 恢复公钥                | 封装文档明文里                           |
| LK 的恢复封装 | `"vault-wrap-recovery-lk/1"`, spaceId, `vdid`, `lk_ver`, `rv`, 临时公钥, 恢复公钥 | `vault_meta.lk_wrap_json` 明文里         |

**恢复 MAC**：`mac = HMAC-SHA256(K_rauth(S), lp("vault-rmac/1", AAD, nonce ‖ ciphertext ‖ tag))`，hex 64 位。VK 与 LK 的恢复封装都带；`S` 就是 AAD 里的 spaceId。验证用常量时间比较，**先验 MAC 再解封装**。

封装（三种）的明文是 32 字节原始钥匙，AEAD 钥 = `K_wrap`（HKDF info 就是这一行的 AAD 字节），AEAD 的 AAD 也是同一串字节。所以 `key_kind`（`vk` / `lk`）、空间、纪元或电脑与 `lk_ver` 同时绑在钥匙派生、AEAD 与 MAC 上，互换任何一项都解不开或验不过（§9.6 有互换向量）。

### 4.4 本机条目密文

- 明文 = JCS `{"note": 备注, "v": 1, "value": b64url(值字节)}`。
- `vault_items.nonce`、`cipher` = §4.2；钥 `K_local(lk_active)`；AAD = §4.3「本机条目」。
- 历史行（`vault_item_history`）与快照行（`vault_rekey_items`）用同一格式、同一 AAD（条目 ID 是原条目的 ID）。
- **轮换 LK**（§3.2 的两步）：先把新版本落盘进 keyring；然后一个写事务：`vault_items`、`vault_item_history`、`vault_rekey_items` 的全部行用新版本重新加密、`lk_ver` 改成新版本，`vault_local.lk_active` 改成新版本，满足 §6.6 条件时在同一事务里重做 `lk_wrap_json`；提交。超出写入预算或失败 → 整体回滚，库仍全部是旧版本。
- **备份一致性**：由 §3.1 的 I6，任何已提交的库状态（所以任何整库备份，`store/src/backup.rs:488` 的 `VACUUM INTO`）里的密文只用一把 LK，就是那份备份里的 `lk_active`。`lk_wrap_json` 封装的是同一把（`lk_ver = lk_active`），以下情形除外，设置页如实提示：没生成过恢复码（`lk_wrap_json` 为空）；`rauth_pending = 1` 期间轮换过 LK（保留的是旧版本的封装，ADR-020 §5.7 已接受的降级）。用恢复码打开备份（§6.6）先核对 `lk_wrap_json.lk_ver = lk_active`，不等 → `VAULT_RECOVERY_NOT_FOUND`（这份备份不能用恢复码打开）。

### 4.5 云端文档

全部在 `<D>/v/` 下，外层是同步规格 §5.1 的信封 v2。下表是**外层明文**（一律 JCS）。字段全部必需；遇到不认识的 `v`、`k` 或字段按 §4.5.1 处理。

| 键               | 写法               | 外层明文                                                | 内层明文（AEAD 之后） |
| ---------------- | ------------------ | ------------------------------------------------------- | --------------------- |
| `v/m`            | 可变，按修订号 CAS | `{"c","e","k":"vm","n","v":1}`                          | 清单，见下            |
| `v/j/<jid>`      | CAS 0              | `{"at","jid","k":"vj","name","pk","site","v":1,"vdid"}` | —                     |
| `v/w/<e>/<vdid>` | CAS 0              | `{"c","e","fpk","from","k":"vw","n","to","v":1}`        | 32 字节 VK_e          |
| `v/r/<e>.<rv>`   | CAS 0              | `{"c","e","epk","k":"vr","mac","n","rpk","rv","v":1}`   | 32 字节 VK_e          |
| `v/i/<V>`        | 可变，按修订号 CAS | `{"c","e","k":"vi","n","v":1}`                          | 指针，见下            |
| `v/c/<地址>`     | CAS 0              | `{"c","e","k":"vc","n","v":1}`                          | 正文，见下            |

- `pk`、`fpk`、`epk`、`rpk` 是 b64url 的 32 字节公钥；`at` 是 Unix 毫秒；`name` ≤ 64 个字符（电脑名）；`from`、`to`、`vdid` 是 §2.4 的 `vdid`，读取方必须核对 `vdid` 与对应公钥相符：比较完整公钥，同一 `vdid` 而公钥不同 → 拒绝这份文档，不覆盖 `vault_devices`。
- **指针**内层：`{"b": 正文地址 | null, "id": 条目 ID, "r": vrev, "s": "active" | "deleted" | "detached", "v": 1}`；`s = "active"` 时 `b` 必须非空，其余必须为 `null`。
- **正文**内层：`{"id", "kind", "name", "note", "v": 1, "value": b64url(值字节)}`。
- **清单**内层：

```json
{
  "v": 1,
  "ver": 7,
  "level": 1,
  "ehi": 1,
  "members": [
    {
      "id": "vd…",
      "pk": "<b64url>",
      "site": 0,
      "name": "台式机",
      "by": null,
      "via": "anchor",
      "at": 1765400000000
    },
    {
      "id": "vd…",
      "pk": "<b64url>",
      "site": 1,
      "name": "笔记本",
      "by": "vd…",
      "via": "sas",
      "at": 1765400100000
    }
  ],
  "revoked": [{ "id": "vd…", "pk": "<b64url>", "site": 2, "at": 1765500000000 }],
  "rpk": "<b64url> | null",
  "rv": 1,
  "rauth": "<b64url 32 字节> | null",
  "next": null
}
```

- `members` 按 `id` 排序，最多 `MEMBERS_MAX`；`via` ∈ `anchor` / `sas` / `recovery`；`by` 是批准者 `vdid`（锚与恢复码加入为 `null`）。
- `site`：成员所在电脑的机器号（同步规格 §2.1）。加入申请自报，批准方核对它是名册里未撤销的机器（§6.4）；撤销时按它找到被撤销的成员（§6.5）。
- `revoked`：被撤销电脑的 `{id, pk, site, at}`（`at` = 撤销时间），按 `id` 排序，最多 `REVOKED_MAX`，超出时去掉 `at` 最早的；同一 `id` 只出现一次。`members` 与 `revoked` 的 `id` 不得相交。
- `rauth` 是当前空间、当前恢复码的 `K_rauth(S)`（§6.6），换空间后用户补输入恢复码之前为 `null`；`rpk` 与 `rv` 是当前恢复公钥与版本，没有恢复码时 `rpk = null`、`rv = 0`。
- `ehi`：这个空间里**被占用过的最大纪元号**（§6.6 的占位会把它加一，取消了也不回退）；`ehi ≥` 外层 `e`。
- `next`：进行中的换纪元占位，`null` 或 `{"at", "by", "cid", "e", "rv"}`（`by` 是发起者 `vdid`，`cid` 32 hex，`e` 是目标纪元，`rv` 是目标恢复版本），§6.6。
- **大小**：上限按**最终序列化后的外层明文字节数**判断（同步规格 §5.1「大小按最终序列化后的完整明文判断」）。生成文档的函数在写进 `vault_outbox` 之前量一次实际字节数：`v/c/` ≤ `OBJECT_MAX_PLAINTEXT`，其余 ≤ `MUTABLE_MAX_PLAINTEXT`，超过就拒绝这次写入（`VAULT_ITEM_TOO_LARGE`；清单超限是实现错误，`INTERNAL_ERROR`）。参考量级（不作为判断依据）：2 MiB 的值经正文与外层两层 b64url，外层明文约 3.73 MiB；指针外层约 400 字节；64 个成员加 256 条撤销记录的清单约 60 KB。
- **列举**：恢复时列 `v/r/<e>.` 下的文档，传给中继 `prefix` 参数的是字面前缀 `<D>/v/r/<e>.`（`sync/src/relay.rs` 的 `list_documents` 处理分页）；文中的 `v/r/<e>.*` 只是通配写法。

#### 4.5.1 字段取值与版本处理

| 字段              | 取值                                                                         |
| ----------------- | ---------------------------------------------------------------------------- |
| `v`（外层与内层） | 本版只有 `1`                                                                 |
| `e`               | 0 ～ 2³¹−1 的整数；在文档键里写十进制、无前导零                              |
| `rv`              | 0 ～ 2³¹−1；`v/r/` 的键与外层 `rv` 必须相同，且 ≥ 1                          |
| `ver`             | 1 ～ 2⁵³−1                                                                   |
| `ehi`             | `e` ～ 2³¹−1                                                                 |
| `level`           | 本版只有 `1`（密钥库格式等级，`VAULT_FORMAT`；与同步名册的协议等级是两回事） |
| `at`              | 0 ～ 2⁴⁸−1                                                                   |
| `site`            | 0 ～ `MAX_SITE`（同步规格 §1）                                               |
| `n` / `c`         | b64url，解码后 12 字节 / ≥ 16 字节                                           |
| `mac`             | 64 位小写 hex                                                                |
| `jid`、`cid`      | 32 位小写 hex                                                                |

读到的文档不合上表或 §4.5，按下表分三类处理。**任何一类都不改本机状态，也不成为覆盖云端的理由**（§6.3）：

| 类         | 判定                                                                                                     | 处理                                                                                                                                                                 |
| ---------- | -------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **不兼容** | 外层或内层 `v` 不是 1；`k` 不认识；认证通过的内层里有不认识的字段                                        | `Unknown(UPGRADE)`（§6.0）。可变文档（`v/m`）→ 停止密钥库同步，状态 `VAULT_UPGRADE_NEEDED`；指针 → 这个条目暂停上传与接收，状态同上；不可变文档 → 不使用。升级后重读 |
| **缺钥**   | 外层合法，`e` 不是本机在用纪元                                                                           | `e` 大于在用纪元 → 经受信封装取钥（§6.0.2），取到前是 `Unknown(NO_KEY)`，并触发 §6.6「采用新纪元」；小于 → 旧纪元，只用于 §6.0.4 第 4 条的旧纪元替换                 |
| **损坏**   | 外层 `v = 1` 却缺字段、多字段或取值越界；`e` 是在用纪元但 AEAD 认证失败；内层取值越界；`vdid` 与公钥不符 | `Unknown(CORRUPT)`（不是「不存在」），记诊断 `VAULT_INTEGRITY`；指针的修复只能由用户触发（§6.3）                                                                     |

理由：密钥库文档只能由持当前纪元 VK 的成员写出，合法的新版本写入方一定会改 `v`。所以同一 `v` 下的多余字段不是「要保留的扩展」，而是损坏或版本错配；但它也不能当成覆盖依据（合法的新版本可能加字段），所以一律停下来等升级或用户确认，不自动处理。协议等级见 §5.5「同步等级」。

### 4.6 封装

| 封装          | 发送方私钥               | 接收方公钥     | 存在哪                              |
| ------------- | ------------------------ | -------------- | ----------------------------------- |
| 成员封装      | 发送方的身份私钥（静态） | 接收方身份公钥 | `v/w/<e>/<vdid>`                    |
| VK 的恢复封装 | 每次新取的临时私钥       | 恢复公钥       | `v/r/<e>.<rv>`，带 `mac`            |
| LK 的恢复封装 | 每次新取的临时私钥       | 恢复公钥       | `vault_meta.lk_wrap_json`，带 `mac` |

`lk_wrap_json` = JCS `{"c","epk","k":"lr","lk_ver","mac","n","rpk","rv","space","v":1,"vdid"}`。接收方解开成员封装时，`fpk` 必须满足下面之一，否则拒绝这份封装：

- 本机 `vault_devices` 里未撤销的成员，`trust ∈ {DIRECT, MANIFEST}`，且 `pk` 与 `fpk` 逐字节相同；
- **自封装**：`trust = SELF` 的那一行，且 `fpk` 与 keyring 里本机身份公钥 `id.pk` 逐字节相同（`from` 也必须等于本机 `vdid`）。只在两种情形出现：换纪元的发起方读到自己写的 `v/w/<t>/<自己>`；用恢复码打开备份后重新加入之前不会出现（那时没有身份）。发起方采用自己发起的纪元时**不依赖**这份封装：直接用 `vault_epoch_change.vk_fp` 指向的准备钥匙，读到自封装时只核对解出的钥匙与准备钥匙相同（§6.6）。

### 4.7 核对码

```text
sas = b32c( SHA-256( lp("atm-vault-sas/v1", level, spaceId, jid, 申请方公钥, 批准方公钥) )[0..16] )
```

16 字节 = 128 位，`b32c` 得 26 个字符，显示成 `5-5-5-5-6` 分组（例 `3ZY6Q-GEKJM-10XED-3H62E-FGDA6R`）。两边各自用自己算的结果显示，用户核对的是整串。

### 4.8 恢复码

```text
R = 32 个系统随机字节
check = SHA-256("atmv1" ‖ R)[0..2]
恢复码 = "atmv1:" + 每 5 个字符一组用 "-" 连接( b32c(R ‖ check) )
```

`R ‖ check` 是 34 字节 = 272 位，`b32c` 得 55 个字符（最后一个字符的低 3 位是补的 0），11 组。解析：去掉前缀，按 §2.5 解码成 34 字节，核对 `check`，不符 → `VAULT_RECOVERY_CODE_INVALID`（只说「恢复码有误，请检查」，不说哪一位）。

## 5. 状态机

### 5.1 条目

条目的状态由两张表合起来表示（§3.1 的不变量 I1～I6）。下文的状态名：

| 状态       | `vault_items`                                                            | `vault_sync`                                                                  |
| ---------- | ------------------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| `LOCAL`    | `mode = LOCAL`                                                           | 无                                                                            |
| `SYNCED`   | `mode = SYNCED`，`vrev = r`                                              | `(r, active)`                                                                 |
| `DETACHED` | `mode = DETACHED`；`vrev` 非空 = 未改过的那一版，`NULL` = 脱离后本机改过 | `(r, detached)`，或关闭同步之后的 `(r, active)`（I5）                         |
| `TOMB`     | 无                                                                       | `(r, deleted)` 或 `(r, detached)`：墓碑、脱离标记（本机没有或已删掉私有副本） |
| 无         | 无                                                                       | 无                                                                            |

**本机写入**（§6.1；「新 `vrev`」= `sync::tx_hlc` 分配，§2.1）：

| 从         | 事件                 | 到                                     | 同时做                                                                                                |
| ---------- | -------------------- | -------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| 无         | 新建，不同步         | `LOCAL`                                | —                                                                                                     |
| 无         | 新建，勾选同步       | `SYNCED`                               | 新 `vrev`；自有写入记录；上传                                                                         |
| `LOCAL`    | 改值 / 改名 / 改备注 | `LOCAL`                                | 旧值进历史 `OVERWRITTEN`                                                                              |
| `LOCAL`    | 勾选同步             | `SYNCED`                               | 新 `vrev`；自有写入记录；上传                                                                         |
| `LOCAL`    | 删除                 | 无                                     | 值进历史 `DELETED`                                                                                    |
| `SYNCED`   | 本机改               | `SYNCED`                               | 新 `vrev`；旧值进历史（带旧 `vrev`）；自有写入记录；上传                                              |
| `SYNCED`   | 本机删除             | `TOMB`（`deleted`）                    | 新 `vrev`；值进历史 `DELETED`；删 `vault_items` 行；自有写入记录；上传 `deleted` 指针                 |
| `SYNCED`   | 本机停止同步         | `DETACHED`                             | 新 `vrev`；`vault_sync = (新, detached)`；`vault_items.vrev` 不变；自有写入记录；上传 `detached` 指针 |
| `DETACHED` | 本机改               | `DETACHED`                             | 旧值进历史；`vault_items.vrev = NULL`；不上传，不改 `vault_sync`                                      |
| `DETACHED` | 本机「重新同步」     | `SYNCED`                               | 新 `vrev`；当前值作为 `active` 上传；自有写入记录                                                     |
| `DETACHED` | 本机删除             | `TOMB` 或（I5 时）只剩 `vault_sync` 行 | 值进历史 `DELETED`；删 `vault_items` 行；不上传，不改 `vault_sync`                                    |

**接受一个远端状态** `apply(id, r, s, 正文)`：接收（§6.2 第 7 步）、保留方重建（§6.5）共用这一个函数，前提是 `r` 大于本机 `vault_sync.vrev`（没有这一行视为 −∞），正文已按 §6.2 认证（`s = active` 时）。

| 本机                                    | 收到 `active`                                                                                        | 收到 `deleted`                                                             | 收到 `detached`                                                         |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- | ----------------------------------------------------------------------- |
| 无，或只有 `vault_sync` 行（含 `TOMB`） | 新建 `vault_items(mode = SYNCED, vrev = r)`；原来是 `deleted` 时提示「已删除的条目被另一台电脑恢复」 | 只写 `vault_sync`（首次收到墓碑也一样：只记高水位，不建 `vault_items` 行） | 只写 `vault_sync`（首次收到脱离标记：本机从未有过值，没有可保留的副本） |
| `SYNCED`                                | 换值；旧值进历史 `OVERWRITTEN`（记 `source_site`）                                                   | 值进历史 `DELETED`；删 `vault_items` 行                                    | `mode = DETACHED`，保留本机副本，`vault_items.vrev` 不变                |
| `DETACHED`，未改过                      | 换值，`mode = SYNCED`；旧值进历史 `OVERWRITTEN`                                                      | 值进历史 `DELETED`；删 `vault_items` 行                                    | `vault_items` 不动                                                      |
| `DETACHED`，改过                        | 本机值进历史 `DETACHED_LOCAL`；换值，`mode = SYNCED`；提示                                           | 本机值进历史 `DETACHED_LOCAL`；删 `vault_items` 行；提示                   | `vault_items` 不动                                                      |
| `LOCAL`                                 | 不可能（`LOCAL` 条目的 ID 从未发布过）→ 完整性错误，什么都不改，记 `VAULT_INTEGRITY`                 | 同左                                                                       | 同左                                                                    |

- 每一格都同时：`vault_sync ← (r, s)`；`vault_items` 换值时 `vault_items.vrev = r`；§6.1 末段的自有写入处理。
- 「较新」= `r` 大于本机 `vault_sync.vrev`；不大于的一律不调用 `apply`（§6.2）。
- `TOMB` 保留到 §6.13 的墓碑清理；它的 `vrev` 是回放防线。
- 删除与脱离只产生指针，**任何路径都不为它们解密或生成正文**（§6.5、§6.6 同样）。

### 5.2 授权命令

授权行只有两个持久状态：`ACTIVE`、`REVOKED`（终态）。能不能运行由下面的条件现算（运行时第 1 步与「每次确认」的用户点击之后各算一次，§6.7），`list` 与错误都给出第一条不满足的原因：

| 序  | 条件                                                  | 不满足时的 `status` / 错误 `reason`                                                                                         |
| --- | ----------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| 1   | `status = ACTIVE`                                     | `REVOKED`                                                                                                                   |
| 2   | `approved_digest = def_digest`                        | `NEEDS_APPROVAL`                                                                                                            |
| 3   | `expires_at` 为空或晚于现在                           | `EXPIRED`                                                                                                                   |
| 4   | `session_id` 为空，或等于发起会话且会话未关闭         | `SESSION`                                                                                                                   |
| 5   | 每个绑定的条目有 `vault_items` 行                     | `MISSING_ITEM`（`vault_sync` 是 `active`、或已认证的较新 `active` 指针的正文还在下载时为 `SYNCING`）                        |
| 6   | `program`（以及 `interpreter`）文件存在               | `INVALID_PROGRAM`                                                                                                           |
| 7   | 密钥库可用                                            | `VAULT_UNAVAILABLE`                                                                                                         |
| 8   | 项目不在回收站（`projects.lifecycle` 不是 `TRASHED`） | `PROJECT_TRASHED`（错误码用现有的 `PROJECT_LIFECYCLE_CONFLICT`，`domain/src/error.rs:118`；§3.3：永久删除前不会再有新运行） |

- 用户在界面上保存授权 = 同一个 USER 动作里写定义并令 `approved_digest = def_digest`；界面在保存前显示完整的程序、参数、目录、绑定。
- 批准 Agent 的申请：生成 `ACTIVE` 授权（`from_request` 指回申请），申请变 `APPROVED`。
- 任何不经用户的代码路径改了定义（迁移、格式升级），`def_digest` 重算后与 `approved_digest` 不等 → `NEEDS_APPROVAL`。

### 5.3 申请（`vault_requests.state`）

`PENDING` →（用户批准）`APPROVED` ｜（用户拒绝）`REJECTED` ｜（满 `REQUEST_TTL`）`EXPIRED`。每项目 `PENDING` 达到 `REQUEST_PENDING_MAX` 时新申请返回 `SECRET_REQUEST_LIMIT`。同一项目、同名、同 `argv`、同 `secrets` 的 `PENDING` 申请已存在时，返回那一条（幂等），不新建。

### 5.4 运行（`vault_runs.state`）

```text
           ┌──────────── 用户拒绝 / CONFIRM_WAIT 超时 ───────────► DENIED
WAITING_USER ── 用户点「运行」──┐
                                ▼
(无确认) ─────────────────► STARTING ── 起进程失败 ─────────────► FAILED
                                │
                                └─ 出生标识已提交 ─► RUNNING ─┬─ 退出 ─► EXITED（exit_code）
                                                              ├─ 超时 ─► TIMEOUT
                                                              └─ 取消 ─► CANCELLED
宿主启动时，凡是 WAITING_USER / STARTING / RUNNING ─────────────────► INTERRUPTED
```

`fail_reason` 取值：`GRANT_CHANGED`、`ITEM_MISSING`、`DIR_ACL`、`DIR_CREATE`、`JOB`、`CREATE_PROCESS`、`BIRTH_RECORD`、`CWD`。`dir_state` 独立推进：`NONE`（没有 file 绑定）或 `PLANNED` → `PRESENT` → `REMOVED`／`REMOVE_FAILED`（§6.7）。

### 5.5 密钥库同步（`vault_meta.sstate`）

| 从         | 事件                                                          | 到                                           |
| ---------- | ------------------------------------------------------------- | -------------------------------------------- |
| `OFF`      | 本机是空间里第一台打开密钥库同步的（`v/m` 不存在）            | `ACTIVE`（锚，§6.4）                         |
| `OFF`      | `v/m` 已存在，用户点「使用同步的密钥」                        | `JOINING`                                    |
| `JOINING`  | 收到给本机的成员封装、用户在本机确认核对码                    | `ACTIVE`                                     |
| `JOINING`  | 满 `JOIN_TTL` 或用户取消                                      | `OFF`                                        |
| `OFF`      | 用恢复码加入（§6.6）                                          | `ACTIVE`                                     |
| `ACTIVE`   | ADR-019 撤销第 1 步冻结（发起方）或粘贴新配对码切面（保留方） | `REKEYING`                                   |
| `REKEYING` | §6.5 的切换事务提交                                           | `ACTIVE`（新空间）                           |
| `ACTIVE`   | 用户关闭密钥库同步                                            | `OFF`（见下「关闭同步」）                    |
| `ACTIVE`   | 读到 `e` 大于在用纪元的已认证清单                             | `ACTIVE`（§6.6「采用新纪元」，在用纪元加一） |

**关闭同步**（USER）：有 `vault_epoch_change` 行、`sstate = REKEYING` 或 `lk_rotate_rv` 非空时拒绝（`VAULT_RECOVERY_CHANGE_BUSY`，先等这些做完）。否则一个写事务：

- 全部 `SYNCED` 条目改 `DETACHED`（`vault_items.vrev` 不变），`vault_sync` 不动（I5；以后重新打开时仍是回放防线）；
- `vault_meta.sstate = OFF`，`jid`、`join_expires_at` 置 `NULL`；**`space_id`、`epoch`、`vk_fp`、`rauth_fp`、`rpk`、`rv`、`manifest_ver` 保留**，作为「停用的同步引用」；`lk_wrap_json` 保留；
- `vault_outbox` 里 `PENDING` 的改 `VOID`；`vault_devices`、`vault_own_writes` 保留；
- 不写云端。

钥匙随之保留：保留集合按指纹看引用，不看 `sstate`（§3.2），所以停用引用指着的 VK 与 `K_rauth` 不会被启动回收删掉；启动检查在 `OFF` 时只要求 LK，停用引用指着的钥匙缺了也不算不可用（只是不能直接恢复，见下）。

**重新打开同步**（USER，`OFF`）：`sync::require_level(2)`；然后按 §6.0 判定。`ctx.hw` = 停用引用的 `(space_id, epoch, manifest_ver)`，`ctx.trust` = 保留下来的 `vault_devices`（关闭同步不清它）。先看本机事实，再看 `observe(v/m)`；验证期间停用引用与钥匙一律保留，`sstate` 仍是 `OFF`：

| 情形                                                                                                                       | 依据                                                                                               | 处理                                                                                                                                                                                                                                         |
| -------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 没有停用引用                                                                                                               | 本机事实                                                                                           | 走 §6.4「加入」或「用恢复码加入」                                                                                                                                                                                                            |
| 停用引用的 `space_id` 不是本机当前的机器空间，或 keyring 里没有 `vk_fp`（`rauth_fp` 非空时也包括它）指向的钥匙，或没有身份 | 本机事实：引用已失效                                                                               | 一个写事务清掉停用引用（之后按保留集合删钥匙），走「加入」                                                                                                                                                                                   |
| `CURRENT`，本机 `vdid` 在 `members` 里、不在 `revoked` 里                                                                  | 已认证、不比本机旧                                                                                 | 核对 §3.2 的 `ACTIVE` 钥匙集合齐全（`id`、`vk_fp`、非空的 `rauth_fp`），一个写事务：`sstate = ACTIVE`，`manifest_ver`、`rpk`、`rv`、`rauth_fp` 取这份清单（`ver` 只会 ≥ 停用的；`rauth` 与停用的不同 → 先落盘）；之后拉取全部 `v/i/`（§6.2） |
| `ADVANCED`，本机在 `members` 里                                                                                            | 已认证（受信封装的 `fpk` 在保留的 `vault_devices` 里）                                             | VK_e 落盘；一个写事务同时完成恢复与采用：`sstate = ACTIVE` 加上 §6.6「采用新纪元」第 b 步的全部内容；之后同上                                                                                                                                |
| `CURRENT`，本机 `vdid` 不在 `members` 里或在 `revoked` 里                                                                  | 与本机事实矛盾：同一空间里的清单只增不减成员（合并是并集，§6.3；撤销会换空间，§6.5），本机曾是成员 | 等待并标 `VAULT_INTEGRITY`；停用引用与钥匙不动；用户可以重置（§6.0.6 `reopen`）                                                                                                                                                              |
| `STALE`、`Absent`、`Unknown`（读不到、损坏、不兼容、受信封装还取不到、比停用的清单旧）                                     | 不能确定                                                                                           | **等待**：保持 `OFF`、停用引用与钥匙都不动；`VAULT_REOPEN_PENDING`，退避重试；用户可以重置（§6.0.6 `reopen`）                                                                                                                                |

本机被撤销时，ADR-019 的撤销会让本机离开机器空间（同步规格 §6.15），表现为第二行的「`space_id` 不是本机当前的机器空间」这一本机事实，而不是某份清单里少了本机。

用恢复码打开备份（§6.6）也落到 `OFF`，但没有停用引用、也没有身份，走上表第一行。

`rauth_pending` 是独立标志（§6.6）。`JOINING` 与 `OFF` 时不读写任何 `v/` 文档，只有 `JOINING` 读 `v/w/<e>/<自己的 vdid>` 与 `v/m`。

**同步等级**（ADR-020 §5.1 的 `vault1`）：同步规格 §6.17 定义「等级 2 = 等级 1 + 能力 `vault1`」，密钥库的 `v/` 文档只在名册 `level ≥ 2` 时读写。打开密钥库同步（锚、加入、用恢复码加入、重新打开）的第一步调用同步规格 §6.17.1 的 `sync::require_level(2)`（它读名册之前先执行同步规格的 `reconcile()`，名册里有待生效的 `want` 时会先尝试让它生效；密钥库这边的调用方式不变）：`Ok` → 继续；`Err(SYNC_LEVEL_INCOMPATIBLE)` → 不打开，返回 `VAULT_LEVEL_INCOMPATIBLE`（列出要升级的电脑），也不写任何 `v/` 文档。不认识 `vault1` 的电脑不列 `v/` 前缀，不受影响。

## 6. 算法

### 6.0 读取、认证与判定（通则）

凡是「读云端 → 决定本机怎么做」的地方都经同一个函数 `observe`，各流程只在它的结果上列自己的判定表。`observe` 的输入全部来自本机已提交的状态，不来自被读的文档本身。

#### 6.0.1 输入：判定上下文

```text
ctx = {
  space:  这次读的是哪个空间（在用空间，或流程登记的目标空间）
  keys:   可用 VK = 在用的 VK（vault_meta.vk_fp）∪ 本流程登记的准备钥匙（§3.2 的三处登记）
  trust:  受信成员集合 T 与撤销集合 X，每项是 (vdid, 完整公钥, site)：
            sstate = ACTIVE        → T = vault_devices 中未撤销的行，X = 已撤销的行
            JOINING                → T、X = vault_trust 的 JOIN 范围（§6.4、§6.6 在发布之前写入）
            REKEYING               → T = vault_trust 的 REKEY 范围中 RETAINED 的行，X = REVOKED 的行（§6.5 在使用任何新空间封装之前写入）
  hw:     清单高水位 (space, e, ver)：ACTIVE / REKEYING 取 vault_meta 的 (space_id, epoch, manifest_ver)；
          OFF 的停用引用取同样三列；JOINING 取 vault_trust_basis 的 JOIN 行；换空间的新空间取 (S', 0, 0)
  op:     本流程的登记（vault_epoch_change 行、vault_rekey 行、JOINING 的 join_via），可以为空
}
```

#### 6.0.2 按文档种类的认证方式

| 文档                | 「已认证」的含义                                                                                                                                                                                                                                               | 所需材料                                                                                                                                                     |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `v/m`、`v/i`、`v/c` | 外层合法（§4.5.1），外层 `e` 的 VK 能拿到，AEAD 认证通过，内层合法且与文档键一致                                                                                                                                                                               | 外层 `e` 的 VK：`keys` 里有；或外层 `e` 大于 `hw.e` 时，经**受信封装**取得：`v/w/<e>/<自己>` 的 `fpk` 在 `T` 里、不在 `X` 里（§4.6 的逐字节核对），解出的 VK |
| `v/w/<e>/<自己>`    | `fpk` 在 `T` 里、不在 `X` 里，`K_wrap` 解得开                                                                                                                                                                                                                  | 本机身份私钥 + `T`                                                                                                                                           |
| `v/r/<e>.<rv>`      | 分成两种，**不得混用**：**来源认证** = 外层合法、`rpk` 与 `rv` 等于已认证清单、`mac` 用 `K_rauth(S)` 验证通过（成员就能做）；**内容核对** = 来源认证之外，再用 `rsk` 解封装、解出的钥匙等于对应的 VK（只有用户这次正在输入恢复码时才能做，§6.6「核对恢复码」） | `K_rauth(S)`；内容核对另需 `rsk`                                                                                                                             |
| `v/j/<jid>`         | 不认证；只作为展示给用户核对核对码的申请                                                                                                                                                                                                                       | —                                                                                                                                                            |

#### 6.0.3 结果

```text
observe(ctx, 逻辑键) -> Absent | Unknown(原因) | Authenticated(文档, 外层 e, 认证用的钥匙, 新鲜度)
  读失败、超时                                    → Unknown(NETWORK)
  404                                             → Absent
  不合 §4.5.1：不兼容 / 损坏                        → Unknown(UPGRADE) / Unknown(CORRUPT)
  §6.0.2 的材料拿不到（没有这个纪元的 VK、受信封装还没有） → Unknown(NO_KEY)
  认证失败                                        → Unknown(CORRUPT)
  否则 Authenticated；v/m 另算新鲜度（相对 ctx.hw，要求 space 相同）:
    外层 e < hw.e，或 e = hw.e 且 ver < hw.ver        → STALE   （比本机已提交的旧）
    e = hw.e 且 ver ≥ hw.ver                         → CURRENT
    e > hw.e（只可能经受信封装认证），且 e ≤ 清单的 ehi、本机在 members 里 → ADVANCED
    e > hw.e 但不满足后两条                            → Unknown(CORRUPT)
```

损坏、不兼容的文档是 `Unknown`，**不是** `Absent`（§4.2、§4.5.1 都按这里的分类）。

#### 6.0.4 前提与授权

1. **信任与钥匙只随「已认证、且不比本机旧」的状态改变**。改 `vault_meta`、`vault_devices`、`vault_trust`，删钥匙，放弃进行中的操作，只能依据 `Authenticated` 且新鲜度为 `CURRENT` 或 `ADVANCED` 的清单（或下表列出的本机事实、用户重置）。`STALE` 的清单当作 `Unknown` 处理：不降低本机已知版本，不撤销成员资格，不清理钥匙（ADR-020 §5.3 清单单调）。
2. **`Unknown` 与 `STALE` 不授权任何改变**：结论是等待，状态显示原因（`VAULT_INTEGRITY`、`VAULT_UPGRADE_NEEDED`、`VAULT_EPOCH_PENDING` 都只是等待的诊断标签），按 1、2、4…分钟退避，最长每小时一次。但它们**也不阻止**下面第 4 条由本机事实授权的既定动作。
3. **`Absent` 只授权两件事**：重做本流程自己的 CAS 0 创建（CAS 保证不会盖掉别人写的）；以及第 4 条里明确写了「404 也可以」的动作。
4. **本机已提交的事实授权既定动作**。下表的动作的授权来自本机库里已提交的事实，读到的文档只用来提供修订号（做 CAS）和外层字段，不作为信任依据：

| 动作                                                                          | 授权它的本机事实                                                                                                    | 对读到的文档的要求                                                                                                                   |
| ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| 重传发件表里的记录（§6.3）                                                    | 这条记录已在发件表里（一次生成、原样重传）                                                                          | 不可变文档 409 时按 §6.3 比较字节                                                                                                    |
| 旧纪元指针替换（§6.3、§6.6 补发）                                             | 本机已提交采用纪元 `E`（`vault_meta.epoch = E`）；要写的是本机 `vault_sync` 里已接受的版本或自有写入（`vrev` 不变） | 外层合法（§4.5.1），外层 `e < E`；不读内层；CAS 用读到的修订号                                                                       |
| 恢复封装的来源认证（§6.6「恢复封装冲突」、补写）                              | 本机持有在用空间的 `K_rauth`（`rauth_fp`）                                                                          | §6.0.2 的来源认证；结论只是「已有一份恢复封装」，不是「已核对」                                                                      |
| 墓碑清理的本机删除（§6.13）                                                   | 本机这一行满足清理条件（数量与 `TOMB_PURGE_AGE`），且有匹配的清理任务                                               | 云端是同一份墓碑（`Authenticated`、`CURRENT` 纪元、身份相同）才条件删除云端；404 也可以只删本机（云端本来就没有）；其余 → 本机也不删 |
| 本流程在 `step` 已记成提交之后的续做（`SWITCHED`、`META_DONE`、换空间已切换） | 对应的 `step` 已提交                                                                                                | 续做只做「完成本机这一半」，不重新判断云端是否提交                                                                                   |

5. **只有三种依据可以清理钥匙或放弃操作**：`CURRENT` / `ADVANCED` 的已认证状态证明本次操作没有生效；本机事实证明引用已失效（keyring 里没有这把钥匙、本机已换到别的机器空间）；用户重置（§6.0.6）。
6. **已认证但内容不同 ≠ 失败**：可变文档（`v/m`、`v/i`）在本次写入之后可能被别的成员合法推进（清单 `ver` 增大、成员增加、`rauth` 补上、纪元前进）。判定问的是「本次写入是否已经包含在 `CURRENT` / `ADVANCED` 的状态里」，不是「云端是否还等于本次写入的字节」。

#### 6.0.5 总表

各流程在 `observe(v/m)` 的每种结果下怎么做（细节见各节的判定表；「等」= 前提 2）：

| 流程                            | `Absent`                    | `Unknown` / `STALE` | `CURRENT`                                                                                             | `ADVANCED`                                                          |
| ------------------------------- | --------------------------- | ------------------- | ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| 接收清单（§6.2）                | 等                          | 等                  | `ver` 更大才更新 `vault_devices`、恢复字段                                                            | 采用新纪元（§6.6）                                                  |
| 建锚续做（§6.4）                | 重做 CAS 0 创建             | 等；用户可重置      | 用登记的 VK_0 认证 = 本次已建成 → `ACTIVE`                                                            | 本次已建成且之后换过纪元 → `ACTIVE` 并采用                          |
| SAS 加入续做（§6.4）            | 等                          | 等；用户可重置      | 本机在 `members` → `ACTIVE`；不在 → 等（批准方还没合并）                                              | 本机在 `members` → `ACTIVE` 并采用                                  |
| 恢复加入续做（§6.6）            | 等                          | 等；用户可重置      | 本机在 `members` → `ACTIVE`；不在且 `next = null` → 重做合并；`next` 非空 → 等                        | 本机在 `members` → `ACTIVE` 并采用                                  |
| 换空间：发起方续做（§6.5）      | 重做 CAS 0 创建新空间 `v/m` | 等                  | 用登记的 `VK'_0` 认证 = 本次已提交 → 按这份清单切换                                                   | 经 REKEY 受信集合的封装认证 = 本次已提交、之后换过纪元 → 切换并采用 |
| 换空间：保留方准备（§6.5）      | 等（发起方还没建好）        | 等                  | 读 `v/i`、重建                                                                                        | 重建并采用                                                          |
| `CHANGE` 判定（§6.6）           | 等                          | 等；用户可重置      | 见 §6.6 表（仍占位 / 还没占到 / 失去占位 / 本次已提交）                                               | 竞争失败或之后又换过纪元 → 放弃本次并采用                           |
| `CREATE` / `INPUT` 判定（§6.6） | 等                          | 等；用户可重置      | 见 §6.6 表（已提交 / 还没提交 / 没有生效）                                                            | 放弃本次并采用                                                      |
| 重新打开同步（§5.5）            | 等                          | 等；用户可重置      | 本机在 `members` → `ACTIVE`；不在 → 等并标 `VAULT_INTEGRITY`（同一空间里的清单只增不减成员，见 §5.5） | 本机在 `members` → `ACTIVE` 并采用                                  |

`v/i` 与 `v/r` 不改信任状态，它们的结果按 §6.2、§6.3、§6.6 与上面第 4 条处理。

#### 6.0.6 用户重置

长期等待时，用户可以在设置页对当前状态做一次**本机重置**：只改本机，不撤回任何云端提交，不删本机条目的值。每种状态一个确认框（说明「云端可能已经生效，也可能没有」），使用记录 `SYNC_RESET`，接口 `POST /api/v1/vault/sync/reset`（§8.3），请求带 `scope` 与对应的登记 ID，与当前状态不符 → `VERSION_CONFLICT`。

| `scope`       | 适用状态                                               | 本机事务                                                                                                                                                                 | 之后怎样与云端重新对上                                                                                                                                                                                        |
| ------------- | ------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `reopen`      | `OFF` 且重新打开在等待                                 | 清掉停用引用与 `vault_trust`                                                                                                                                             | 走 §6.4「加入」或「用恢复码加入」                                                                                                                                                                             |
| `join`        | `JOINING`（任一 `join_via`）                           | `sstate = OFF`、`join_via = NULL`，清掉登记的钥匙引用与 JOIN 范围的 `vault_trust`；删除 `v/j/<jid>`（尽力）                                                              | 重新加入。`ANCHOR` 时确认框额外警告：若本机建的锚其实已经生效，清掉 VK_0 后这个空间的密钥库将无人能读，只能另建                                                                                               |
| `recovery_op` | 有 `vault_epoch_change` 行（任一 `kind`、任一 `step`） | 删除这一行，带本次 `cid` 的发件记录改 `VOID`；登记的钥匙按保留集合处理（不被 `vault_meta` 引用的删除）；界面提示用户保留新恢复码，同步恢复后用「核对恢复码」确认是否生效 | 已经生效的会经正常路径对上：清单的 `rauth`/`rpk` 由接收清单写入；`CHANGE` 已切换的纪元经本机写过的自封装 `v/w/<t>/<自己>`（`SELF`，§4.6）采用；只占了位的由「取消占位」或 `CHANGE_CLAIM_TTL` 后的手动取消释放 |
| `rekey`       | `REKEYING`（发起方或保留方）                           | `sstate = OFF`，`vault_meta` 的同步引用全部置空，删除 `vault_rekey`、`vault_rekey_items` 与 REKEY 范围的 `vault_trust`，`pinned` 归零，`SYNCED` 条目改 `DETACHED`        | 之后作为新电脑加入新空间（§6.4）；同步规格 §6.15 的撤销不受影响                                                                                                                                               |

### 6.1 本机写入

条目的每次本机修改（新建、改、删、勾选同步、停止同步、重新同步）是**一个**写事务（`store.run_write`），顺序固定：

```text
1  写入防线检查名字与备注（§6.9）；上限检查（§1）；用户路由的前置条件（§8.3：version 相同，或「条目不存在」）
2  若这次写入要产生同步版本（§5.1「本机写入」表里写了「新 vrev」的行）：
     hlc ← sync::tx_hlc(tx)（同步规格 §2.3.1；None → 拒绝这次写入，界面上不该出现）；
     wid ← 16 随机字节；vrev ← (hlc, site, wid)
3  旧值（若有）进 vault_item_history（§5.1 表的 reason，带旧值的 vault_items.vrev）
4  按 §5.1 表写 vault_items（新值用 K_local(lk_active) 加密，§4.4；version = 新版本号，见下）与 vault_sync
5  若第 2 步分配了 vrev：
     vault_own_writes ← upsert (item_id, vrev, state, history_id = NULL, uploaded = 0)
     若 vault_meta.sstate = ACTIVE：按 §4.5 以在用纪元生成文档（active 时先正文、后指针；deleted/detached 只有指针），
         外层明文写进 vault_outbox（PENDING）；同一条目更早的 PENDING 指针文档改 VOID（它们的正文地址进回收队列）
     若 sstate = REKEYING：不生成文档，切换时补（§6.5）
6  使用记录（§6.14）
提交；提交后通知匹配器重建（§6.9）与上传器（§6.3）
```

**版本号**（`vault_items.version`、`vault_grants.version`）：凡是改变一行里用户看得到的内容（名字、值、备注、`mode`；授权的任何字段与 `status`）的事务——本机写入、`apply`（§5.1）、`reset`（§6.5）、历史恢复、迁移或格式升级——都在同一事务里令 `vault_local.version_seq = version_seq + 1`，并把这一行的 `version` 设成它；新建的行（包括同一个条目 ID 删除后被重建：远端恢复、`reset`、历史恢复）也一样。`version_seq` 全库共用、只增，所以同一个 ID 删除重建后的 `version` 一定大于删除前的任何值，拿着旧 `version` 的请求不会误通过。只改 `last_used_at` 不推进。

接受远端版本（§5.1 的 `apply`）把本机值换掉时，若 `vault_own_writes` 里该条目是 `active` 且 `vrev` 等于被换掉的那一版，同一事务把它的 `history_id` 设成刚写的历史行。

### 6.2 接收

连接器按同步规格 §6.10 的方式（变更流 + 每日按前缀核对）发现 `v/` 下的变化；密钥库只处理 `v/m`、`v/w/<e>/<自己>`、`v/r/…`（仅恢复时）、`v/i/…`、`v/c/…`。

**指针**（ADR-020 §5.5 的接收顺序，逐条对应；第 1～4 步就是 §6.0 的 `observe`，第 1～6 步失败都不改本机任何状态，只记诊断）：

```text
1  读外层（同步规格 §5.1 解封）；外层明文按 §4.5、§4.5.1 校验；不兼容或损坏 → 按 §4.5.1 处理，结束
2  外层 e：
     = 在用纪元 → 继续
     > 在用纪元 → 不处理这份指针；触发 §6.6「采用新纪元」（读 v/m 与 v/w/<e>/<自己>）；采用之后由每日核对重读
     < 在用纪元 → 旧纪元，丢弃（ADR-020 §5.8「旧纪元的指针一律不被接受」）
3  K_ptr(e)、AAD = §4.3「指针」，AEAD 解开；失败 → 损坏（§4.5.1），结束
4  内层校验：id 的 V 与文档键一致；s 与 b 的组合合法（§4.5）；有不认识的字段 → 不兼容（§4.5.1）
5  比较 r 与本机 vault_sync.vrev（没有这一行视为 −∞）：
     r < vrev → 丢弃（回放、旧版本）
     r = vrev → 同一版本，不改状态（包括同 vrev 的跨纪元重写，§6.6）；s 不同、或 active 时能取到的正文明文与本机不同 →
               完整性错误，保留本机，记诊断 VAULT_INTEGRITY
     r > vrev → 继续
6  s = active：取 v/c/<b>；外层校验；SHA-256(nonce ‖ c) = b；K_item(e)、AAD = §4.3「正文」（用指针的 id 与 r）解开；
   正文 id 等于指针 id；kind、name、value 合法（§1 的上限）；任一项不符 → 丢弃（正文暂时读不到 → 稍后重试，不改状态）
   s = deleted / detached：没有正文，直接到第 7 步
7  一个写事务：sync::absorb_hlc(tx, r.hlc)（同步规格 §2.3.1）；apply(id, r, s, 正文)（§5.1）；提交；通知匹配器
```

**清单**：外层 `e` 按指针第 2 步同样分三种；在用纪元的用 `K_meta(e)`、AAD §4.3「清单」解开，`ver ≤ vault_meta.manifest_ver` → 忽略；否则校验（§4.5.1 的取值、成员 `id` 与 `pk` 相符、`MEMBERS_MAX`、`REVOKED_MAX`、本机在 `members` 里），一个写事务里：更新 `vault_devices`（新成员 `MANIFEST`；已有的 `DIRECT` 不降级；`revoked` 里的标 `revoked_at`）、`manifest_ver`、`rpk`/`rv`，`rauth` 与本机在用的不同时先落盘进 keyring（§3.2）、再在这个事务里改 `rauth_fp`；按 §6.6 的条件在同一事务里重做 LK 封装。外层 `e` 较大的清单走 §6.6「采用新纪元」，不在这里处理。

### 6.3 上传

按 `vault_outbox.seq` 顺序处理 `PENDING`；`VOID` 的不发。

- **不可变**（`v/c/…`、`v/w/…`、`v/r/…`、`v/j/…`）：CAS 0。409 → 读出、解封外层、与本地 `plaintext` 逐字节比较：相同算成功；不同 → `v/c/` 的地址由密文决定，不可能不同，记完整性错误；`v/w/`、`v/r/` 的键只由一次换纪元或一次加入批准占用（§6.6 的占位保证纪元号不复用），不同说明那个键已被另一次操作占了 → 本次操作失败，按它所属的流程处理（换纪元见 §6.6），**不得**因为对方的文档能认证就算成功。
- **指针**：读当前文档（含修订号 `N`），按 §4.5.1 与 §6.2 第 1～4 步分类，只有下表列出的情形会写：

| 云端现状                                | 处理                                                                                                                                                                                                                                                                                                                                                                                                       |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 不存在                                  | 以修订号 0 CAS 创建                                                                                                                                                                                                                                                                                                                                                                                        |
| 在用纪元、认证通过，`r ≥` 本条的 `vrev` | **不覆盖**，本条标 `DONE`（对方较新或相同，接收流程会处理）                                                                                                                                                                                                                                                                                                                                                |
| 在用纪元、认证通过，`r <` 本条的 `vrev` | CAS 修订号 `N` 覆盖                                                                                                                                                                                                                                                                                                                                                                                        |
| 旧纪元（`e <` 在用纪元）                | CAS 修订号 `N` 覆盖。授权来自本机已提交采用的纪元与本机待传的版本（§6.0.4 第 4 条），读到的文档只提供外层 `e` 与修订号。这是唯一的跨纪元替换：旧纪元的指针已不被任何采用了新纪元的成员接受（§6.2 第 2 步），而持有旧恢复码的人仍能解开旧 VK、伪造旧纪元指针，所以不读它的内容、不拿它比较；本条的版本来自本机已接受或自己写的状态，`vrev` 不变（同 `vrev` 跨纪元重写），以后由在用纪元里的正常比较决定胜负 |
| 较新纪元（`e >` 在用纪元）              | 不写；本条保持 `PENDING`，触发 §6.6「采用新纪元」；采用后本条作废、按新纪元重新生成（§6.6）                                                                                                                                                                                                                                                                                                                |
| 不兼容                                  | 不写；按 §4.5.1 停下                                                                                                                                                                                                                                                                                                                                                                                       |
| 损坏（在用纪元但认证失败等）            | 不写；记 `VAULT_INTEGRITY`，设置页列出该条目，用户点「用本机版本修复云端」后才以修订号 `N` 覆盖（再次读到的仍须是同一修订号、仍是损坏）                                                                                                                                                                                                                                                                    |

409 → 从读当前文档重新开始。成功后：本条是自有写入时 `vault_own_writes.uploaded = 1`；被换掉的旧指针若在在用纪元且认证通过、它的正文是本机写的（`vault_outbox` 里有这个地址），旧地址进回收队列，`BODY_GC` 之后删除。本条标 `DONE` 或作废时，若它的 `body_addr` 最终没有被云端指针引用，`body_addr` 进回收队列（孤儿正文）。

- **清单**：CAS 循环：读、认证、合并、写。合并规则：成员按 `id` 并集（同 `id` 不同 `pk` → 拒绝合并，`VAULT_INTEGRITY`）；`revoked` 并集，再从 `members` 去掉 `revoked` 里的 `id`；`ehi` 取两边较大；`rpk`/`rv`/`rauth` 取 `rv` 较大的一方，`rv` 相同而 `rpk` 不同 → 不合并（换纪元的竞争只能由 `next` 占位裁决，§6.6）；`next` 不在普通合并里改（照抄云端）；`ver = max(两边) + 1`。外层 `e` 必须等于在用纪元，云端清单的 `e` 较大 → 先采用新纪元（§6.6）再重来。
- 一份文档的 `plaintext` 一次生成，重传原样发送（同步规格 §5.1 的 CAS 0 比较靠它）。
- **正文先看指针**：上传 `v/c/` 之前先读它所属条目的指针；按上表这条指针会是「不覆盖」时，正文与指针一起标 `DONE`，正文不上传。
- **回收队列**（`vault_body_gc`）：每条记 `(space_id, 地址, 入队时间)`；满 `BODY_GC` 后删除 `v/c/<地址>`（以列举到的修订号条件删除；404 算完成）。只删本机写过的正文。

### 6.4 打开同步与加入

三种进入 `ACTIVE` 的方式都先在 `JOINING` 下登记要用的钥匙（§3.2「登记先于发布」），`join_via` 记是哪一种；宿主启动时看到 `JOINING`，按 `join_via` 从对应的「续做」继续。续做与 CAS 结果不确定时的处理都是 §6.0 的 `observe(v/m)` 加下面的判定表。

**锚**（空间里第一台，`join_via = ANCHOR`）：

```text
1  sync::require_level(2)（§5.5）；生成身份（若没有）；VK_0 ← 随机，落盘进 keyring
2  一个写事务（登记）：vault_meta ← (sstate = JOINING, join_via = ANCHOR, space_id, epoch = 0, vk_fp = fp(VK_0))；
   vault_trust_basis(JOIN, space_id, 0, 0) 与 vault_trust(JOIN, 自己, TRUSTED, 自己的 site)
3  v/m 以修订号 0 CAS 创建：外层 e = 0，内层 {v: 1, ver: 1, level: 1, ehi: 0, members: [自己, via anchor], revoked: [],
   rpk: null, rv: 0, rauth: null, next: null}（明文进发件表，重试原样重传）
4  成功 → 完成（下）；其余 → 续做
续做（observe(v/m)；ctx.keys = VK_0，ctx.trust = JOIN 范围 = {自己}，ctx.hw = (S, 0, 0)）:
  Absent                       → 重做第 3 步
  CURRENT（VK_0 认证通过）       → 完成（之后被别的成员合法推进过也一样，§6.0.4 第 6 条）
  Unknown（含认证不过）           → 等待；界面提示「这个空间里可能已有别的电脑建的密钥库」，用户可以重置（§6.0.6 `join`）后转「加入」
  （ADVANCED 不会出现：锚没进 ACTIVE 之前没人能批准新电脑、也没有恢复码，所以不会有别人换纪元）
完成：一个写事务：sstate = ACTIVE、join_via = NULL，manifest_ver 等取这份已认证清单；vault_devices 写自己（SELF）；删除 JOIN 范围的 vault_trust
```

**加入**（申请方，`join_via = SAS`）：

```text
1  sync::require_level(2)（§5.5）；生成身份（若没有）；jid ← 16 随机字节；CAS 0 写 v/j/<jid>：{at, jid, name, pk, site, vdid}
   （site = 本机在机器空间里的机器号）
   vault_meta: sstate = JOINING, join_via = SAS, space_id, jid, join_expires_at = now + JOIN_TTL
2  轮询 v/w/<e>/<自己的 vdid>（e 取 v/m 外层的 e）
3  收到封装：fpk 对应的 vdid = from；算 sas(level, spaceId, jid, 自己的 pk, fpk) 显示，用户在本机确认「一致」
   不一致、用户取消或满 JOIN_TTL → sstate = OFF、join_via = NULL；删除 v/j/<jid>（尽力）
4  K_wrap（§4.1，AAD §4.3「成员封装」，发送方 = fpk，接收方 = 自己）解出 VK_e；落盘进 keyring；
   一个写事务（登记，§3.2；此后不再按 JOIN_TTL 过期）：vault_meta.vk_fp = fp(VK_e)、epoch = e；
     vault_trust_basis(JOIN, space_id, e, 0)；vault_trust(JOIN, from, fpk, TRUSTED)——用户刚核对过核对码的批准方，就是续做的信任依据
5  续做（observe(v/m)；ctx.keys = VK_e，ctx.trust = JOIN 范围，ctx.hw = (S, e, 0)）:
     CURRENT，members 含自己与 from     → 一个写事务：vault_devices（from 为 DIRECT，其余 MANIFEST，自己 SELF）、
       sstate = ACTIVE、join_via = NULL、manifest_ver 等取这份清单；删除 JOIN 范围的 vault_trust
     ADVANCED（受信封装来自 from），members 含自己 → 同上，并在同一事务按 §6.6 采用
     已认证，members 不含自己           → 批准方的清单合并还没完成：等待（批准方会重试或作废封装）
     Absent / Unknown / STALE           → 等待
6  拉取全部 v/i/（§6.2）
```

**批准**（任一成员，USER）：列出 `JOIN_TTL` 之内、`vdid` 与 `pk` 相符的 `v/j/*`；核对申请里的 `site` 是名册（同步规格 §5.3）里未撤销的机器，界面同时显示名册里这台机器的名字；用户打开一条时显示 `sas(level, spaceId, jid, 申请方 pk, 自己的 pk)`；用户点「一致，批准」时**重新读一次**这条申请，`jid`、`pk` 与显示时相同才继续；清单的 `next` 非空（正在换纪元，§6.6）→ `VAULT_RECOVERY_CHANGE_BUSY`，稍后再批；写 `v/w/<e>/<申请方 vdid>`（`e` = 在用纪元，发送方 = 自己的身份私钥；409 且内容不同 = 另一台电脑已批准这条申请 → 本机不再合并清单，提示「已由另一台电脑批准」）；CAS 合并清单加入申请方（带申请里的 `site`，`by` = 自己，`via = sas`；CAS 时读到 `next` 非空或 `e` 变了 → 同样放弃，申请方的封装作废）；`vault_devices` 写申请方（`DIRECT`）；使用记录 `DEVICE_APPROVE`。

### 6.5 撤销与撤销边界 BV

接在同步规格 §6.15 上，密钥库的部分在各步「同时」做；任何一步失败记进 `vault_rekey.step` 稍后重试，**不阻止**同步规格的撤销完成。

**发起方**：

```text
冻结（与同步规格 §6.15.1 第 1 步同一个写事务）:
  对每个 vault_sync 行 (id, r, s):
    s = active：正文可得（§3.1）→ 快照行带正文（name、kind、lk_ver、nonce、cipher 原样复制，不解密）；
                正文不可得 → 不进 BV（BV 只含本机真能拿出来的状态，不声称有、实际没有）
    s = deleted / detached → 快照行不带正文
  vault_rekey ← (INITIATOR, step = FROZEN, old_space)；vault_rekey_items ← 这些快照行（就是 BV）
  REKEY 受信依据（§6.0.1）：vault_trust_basis(REKEY, space_id = NULL)；对 vault_devices 中未撤销的每一行：
    site 属于这次被撤销的机器（同步规格 §6.15.1 的撤销目标）→ REVOKED，否则 → TRUSTED（保留成员，含自己）
  vault_item_history 中被 vault_own_writes.history_id 引用的行 pinned = 1
  vault_meta.sstate = REKEYING；vault_epoch_change 若有，作废（删行，keyring 里它准备的钥匙等切换后一并删）
  此后不读写旧空间任何 v/ 文档
建新空间（同步规格 §6.15.1 第 3 步之后，新空间密钥已有）:
  vault_rekey.new_vk_fp 为空（第一次进入这一步）:
    VK'_0 ← 随机；若用户在确认框里输入了恢复码：K_rauth(S') ← 派生（§4.1）；两者落盘进 keyring
    一个写事务（登记，§3.2）：vault_rekey ← (new_space = S', new_vk_fp, new_rauth_fp, step = BUILDING)，vault_trust_basis.space_id = S'，
      并在同一事务里把下面要发布的全部新空间文档（正文、指针、封装、恢复封装、v/m）生成进 vault_outbox（space_id = S'）
  vault_rekey.new_vk_fp 已有（重试）：沿用登记的钥匙与发件表里已生成的明文，原样重传；不得重新生成 VK'_0
  文档内容:
  若有 K_rauth(S')：给 VK'_0 写恢复封装 v/r/0.<rv>
  对 vault_rekey_items 每一行，按原 r 生成新空间纪元 0 的文档（vrev 不变，不分配也不吸收 hlc）:
    active → 用 K_local(lk_ver) 解开，生成正文与指针
    deleted / detached → 只生成指针（b = null），不碰任何正文
  给每个保留成员写 v/w/0/<vdid>
  上传顺序：正文 → 指针 → 封装 → 最后 v/m（以修订号 0 CAS 创建）。v/m 是「新空间密钥库已建好」的提交点：
  v/m：外层 e = 0；内层 ver 1，ehi 0，members = REKEY 里的 TRUSTED，revoked = 旧 revoked ∪ REKEY 里的 REVOKED，
       rauth = K_rauth(S') 或 null，rpk/rv 照旧，next = null
  v/m 的 CAS 0 没有明确成功（409、超时、切换前崩溃后重启）→ 续做（§6.0 的 observe(<新D>/v/m)；ctx.keys = VK'_0，
    ctx.trust = REKEY 范围（T = TRUSTED，X = REVOKED），ctx.hw = (S', 0, 0)）:
    Absent        → 重传发件表里的同一份 v/m
    CURRENT       → 外层 e = 0、用登记的 VK'_0 认证 = 本次已提交（VK'_0 只在本机与收到本机封装的保留成员手里，保留成员不创建 v/m；
                    内容与发件表不同只说明之后被合法推进过：批准了新电脑、补输入了恢复码等，§6.0.4 第 6 条）→ 切换
    ADVANCED      → 受信封装的 fpk 在 TRUSTED 里、不在 REVOKED 里：持新纪元 VK 的是本次保留的成员，而它们只能从本次的 VK'_0 起步
                    （新空间的第一把 VK 只经本机的封装发出），所以本次已提交、之后又换过纪元 → 切换，再采用
    Unknown       → 等待（不删钥匙，不重建新空间）；封装来自 REVOKED 里的电脑也是 Unknown
切换（一个写事务；用 observe 得到的**最新已认证清单** M，而不是发件表里的初始清单）:
  M 的 rauth 非空且与 new_rauth_fp 不同 → 先落盘进 keyring
  vault_meta ← (space_id = S', epoch = 0, manifest_ver = M.ver, rpk = M.rpk, rv = M.rv, sstate = ACTIVE,
                vk_fp = new_vk_fp, rauth_fp = fp(M.rauth) 或 NULL, rauth_pending = M.rauth 为 null ? 1 : 0)
  vault_devices 按 M 重建；M 的外层 e > 0 → 同一事务接着做 §6.6「采用新纪元」第 b 步（VK_e 已在续做时落盘）
  冻结之后本机的自有写入（vault_own_writes 中 uploaded = 0 的）按新纪元生成文档进 vault_outbox
  pinned 归零；删除 vault_rekey、vault_rekey_items 与 REKEY 范围的 vault_trust、vault_trust_basis
提交后：删除 keyring 里旧空间的 vk 与 rauth
```

**保留方**（在用户粘贴新配对码、同步规格 §6.15.2 切面之后开始；与同步的重建分开做，各自一个写事务）：

```text
切面（与同步规格 §6.15.2 切面同一个写事务）:
  vault_meta.sstate = REKEYING；vault_rekey ← (RETAINER, step = CUT, old_space)
  pinned 规则同发起方；vault_epoch_change 若有，作废；此后不读写旧空间 v/ 文档
准备（事务外，可以很久）:
  读新空间的名册（同步规格 §6.15.2 的切面之后本机已有新空间密钥，名册由同步层认证）；一个写事务写 REKEY 受信依据：
    vault_trust_basis(REKEY, S')；vault_devices 中未撤销的每一行：site 在新名册的机器里 → TRUSTED，否则 → REVOKED
    （这一步在使用任何新空间封装之前完成）
  等 v/w/0/<自己>：from 必须在 REKEY 的 TRUSTED 里、不在 REVOKED 里（§4.6 的逐字节公钥核对）；解出 VK'_0，落盘进 keyring；
    一个写事务登记 vault_rekey.(new_space = S', new_vk_fp)（§3.2；崩溃后从封装重新解出的是同一把，登记只是防止被启动回收删掉）
  等 observe(<新D>/v/m) 为 CURRENT 或 ADVANCED（ctx 同发起方续做；它是发起方的提交点，没有它就不读 v/i，否则会把
    没传完的状态当成基准；ADVANCED 说明之后换过纪元，下面按那个纪元读）；Absent / Unknown → 等待
  读新空间全部 v/i 与正文，按 §6.2 第 1～6 步认证，得到 base[id] = (r, s, 正文 | 无)
  发起方的新空间密钥库还没建好 → 一直等，按 1、2、4、8…分钟退避，最长 1 小时（本机照常使用密钥，运行不受影响）
重建（一个写事务）:
  对 ids = base 的键 ∪ 本机 vault_sync 的键:
    own = vault_own_writes[id]，且 own.vrev > base[id].r（base 没有这个 id 时视为 −∞），
          且（own.state ≠ active，或这一版正文可得：history_id 指向的历史行，或 vault_items.vrev = own.vrev）
    result = own 存在 ? own : base[id]
    reset(id, result)（下表）
    result 是 own → 按新纪元生成文档进 vault_outbox（deleted/detached 只有指针），own.uploaded = 0
  sync::absorb_hlc(tx, 全部取自 base 的 result 里 r 的 hlc 最大值)（同步规格 §2.3.1；没有就不调用）
  清单的 rauth 非空 → 先落盘进 keyring（重建事务之前）
  vault_meta ← (space_id = S', epoch = 0, manifest_ver = 清单的 ver, sstate = ACTIVE, vk_fp = new_vk_fp,
                rauth_fp = fp(清单的 rauth) 或 NULL, rauth_pending = 清单的 rauth 为 null ? 1 : 0)
  清单外层 e > 0 → 同一事务接着做 §6.6「采用新纪元」第 b 步
  vault_devices 按新清单重建（被撤销的标 revoked_at）；pinned 归零；删除 vault_rekey 与 REKEY 范围的 vault_trust、vault_trust_basis
提交后：删除 keyring 里旧空间的 vk 与 rauth
```

`reset(id, result)`：把本机这一条设成 `result`，不要求 `result.r` 大于本机（基准可能比本机旧，这正是撤销边界要做的回退）。本机现在的值与 `result` 不同就先进历史 `REKEY`（脱离后改过的私有值用 `DETACHED_LOCAL`）：

| `result`                                     | `vault_sync`    | `vault_items`                                                                             |
| -------------------------------------------- | --------------- | ----------------------------------------------------------------------------------------- |
| 不存在（本机有、新空间没有、也不是自有写入） | 删除这一行      | 有行 → 进历史 `REKEY` 后删除                                                              |
| `(r, active, 正文)`                          | `(r, active)`   | `mode = SYNCED`，值 = 正文，`vrev = r`（本机已是这一版时不动）                            |
| `(r, deleted)`                               | `(r, deleted)`  | 有行 → 进历史 `REKEY` 后删除                                                              |
| `(r, detached)`                              | `(r, detached)` | 有行 → 保留为私有副本，`mode = DETACHED`（原来是 `SYNCED` 时 `vrev` 不变）；没有行 → 不建 |

- **基准是新空间里已认证的状态**，而不只是 BV：新空间里除了 BV，还可能有发起方冻结后的自有写入、别的保留方已补传的自有写入。新空间的文档只有持 `VK'_0` 的成员能写出，而每个成员写进新空间的只有两种来源：发起方的 BV，与各自的自有写入（本节两段算法）。所以「已认证」在这里等价于「BV ∪ 保留电脑的自有写入」，没有放宽 ADR-020 §5.7 的搬运条件；旧空间的文档一律不读。BV 只决定发起方最初写什么。
- 只记最近一次自有写入就够：同一台电脑的 `vrev` 单调递增（ADR-020 §5.7）。
- 「本机有、新空间没有」的行，是别的电脑写的、发起方没收到的版本；按 ADR-020 §5.7 只进历史（`REKEY`），用户可「恢复这一版」（一次新的本机写入）。
- `LOCAL` 条目（没有 `vault_sync` 行）不参与。

### 6.6 恢复码与纪元

同一个空间里，纪元只在「更换恢复码」时变（ADR-020 §5.8）。改清单恢复字段的操作都记在 `vault_epoch_change`（`kind` 区分）：**首次生成**（`CREATE`）与**补输入**（`INPUT`）不换纪元，共用一套步骤；**更换**（`CHANGE`）同空间换纪元。全部共用 §6.0 的判定前提与下面三条规则：

- **云端裁决**：清单 `v/m` 的 CAS 是唯一的提交点。CAS 没有明确成功（超时、响应丢失、409、本机提交步骤之前崩溃）时，一律做下面的「判定」= §6.0 的 `observe(v/m)` 加各自的判定表，五条前提照样成立：`Absent`、`Unknown` 只等待，不放弃、不删钥匙。
- **钥匙沿用**：本次操作登记的准备钥匙（`vault_epoch_change` 的 `vk_fp`、`rauth_fp`）一直沿用到本次操作被判定为提交或放弃，重试不换新钥匙（§3.2「登记先于发布」；换空间与建锚、加入的登记见 §6.5、§6.4）。
- **放弃**：一个写事务删除 `vault_epoch_change` 行、把带本次 `cid` 的发件记录改 `VOID`；提交后从 keyring 删除**只被这一行登记、且不被 `vault_meta` 引用**的钥匙（按指纹判断，所以在用的 VK 与 `K_rauth` 不会被删）。已上传的本次文档成了孤儿，按「更换」第 6 步同样的条件删除（尽力）。

**更换恢复码**（`CHANGE`；USER，`sstate = ACTIVE`，已有恢复码）：

```text
0  R' ← 随机；显示恢复码（§4.8），用户输入最后一组确认已抄下；派生 rsk'、rpk'、K_rauth'(S)
   读并认证当前 v/m：e、ehi、rv、next；next 非空 → VAULT_RECOVERY_CHANGE_BUSY
   t = ehi + 1；VK_t ← 随机；cid ← 16 随机字节
1  落盘：keyring 加入 vk(S, t) 与 rauth(S, rv + 1)（未被引用，§3.2）
   一个写事务：vault_epoch_change ← (CHANGE, cid, S, from_e = e, to_e = t, rv + 1, rpk', fp(VK_t), fp(K_rauth'), PREPARED)；
     vault_outbox ← 给清单里每个成员（含自己）的 v/w/<t>/<vdid>，与 v/r/<t>.<rv+1>（带 mac），cid = 本次
     （带 cid 的文档在 step ≥ CLAIMED 之前不上传）
   内存里的 R'、rsk' 清零
2  占位：CAS 写 v/m（外层仍是 e）：要求云端 e = from_e、ehi = t − 1、rv = 原 rv、next = null；
   写入 next = {at, by: 自己, cid, e: t, rv: rv + 1}，ehi = t，ver + 1
   成功 → 写事务 step = CLAIMED；其余（包括 409）→ 判定（判定为「失去占位」时提示 VAULT_RECOVERY_CHANGE_BUSY）
3  发布钥匙：上传本次的封装（CAS 0；409 且内容不同 → 有人在本次占下的纪元号下写了东西，完整性错误，
   停在这里记 VAULT_INTEGRITY 并等待，钥匙不删；用户可以重置，§6.0.6 recovery_op）；重读 v/m，成员若多于已封装的，补写他们的封装；step = WRAPPED
4  切换：CAS 写 v/m：要求云端 next.cid = 本次；新清单外层 e = t、用 K_meta(t) 加密；
   内层 ver + 1，rpk = rpk'，rv = rv + 1，rauth = K_rauth'(S)，next = null，ehi = t，成员与撤销记录照抄云端
   成功 → 写事务 step = SWITCHED；其余（包括 409）→ 判定
5  本机「采用新纪元」（下文），发起方的写法：钥匙用登记的 VK_t，不依赖自封装；采用事务里删除 vault_epoch_change 行
6  BODY_GC 之后：以列举到的修订号条件删除 v/w/<from_e>/…、v/r/<from_e>.…（旧纪元的钥匙文档，减少旧恢复码能解开的东西）
```

**判定（`CHANGE`）**。宿主启动时有 `vault_epoch_change` 行、或第 2、4 步的 CAS 没有明确成功（包括 409）时执行；这是第 2、4 步失败后的唯一入口。`observe(v/m)` 的可用钥匙 = 在用的 VK、登记的 VK_t、受信封装（§6.0）；同一个 `(S, t)` 下可能同时有本次准备的 VK_t 与获胜方的 VK，keyring 按指纹区分（§3.2）。下表「认证用的钥匙」指 `observe` 实际认证通过用的那一把；外层 `e = from_e` 的各行都要求新鲜度是 `CURRENT`（`ctx.hw` = 在用的 `(space_id, epoch, manifest_ver)`），`STALE` 归入「不能确定」那一行。

| `observe(v/m)`                                                                                                                              | 本机 `step`                | 结论                                                                                                | 动作                                                                       |
| ------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------- | --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| 外层 `e = from_e`（在用 VK），`next.cid` 是本次                                                                                             | 任意                       | 仍占位                                                                                              | `PREPARED` → 记成 `CLAIMED`；从第 3 步继续（`WRAPPED` 从第 4 步）          |
| 外层 `e = from_e`，`next = null`，`ehi = t − 1`，`rv` 未变                                                                                  | `PREPARED`                 | 还没占到                                                                                            | 重做第 2 步                                                                |
| 外层 `e = from_e`，其余情形（`next` 被取消或是别人的 `cid`；`ehi ≥ t` 而 `next` 不是本次）                                                  | 任意                       | 失去占位（已认证的证据，§6.0.4 第 5 条）                                                            | 放弃                                                                       |
| 外层 `e = to_e`，用登记的 VK_t 认证，内层 `rv`、`rpk` 都是本次的                                                                            | 任意                       | **本次已提交**（包括切换 CAS 成功但响应丢失、成功后本机记 `SWITCHED` 之前崩溃、之后又被合法推进过） | 写事务 `step = SWITCHED`，转第 5 步。**不得**放弃                          |
| 外层 `e = to_e`，用受信封装解出的别的 VK 认证                                                                                               | `PREPARED`（从未确认占到） | **竞争失败**：别人占到了同一个纪元号并已切换                                                        | 放弃本次（按指纹只删本次准备的钥匙），然后走「采用新纪元」                 |
| 外层 `e > to_e`，用受信封装认证                                                                                                             | 任意                       | 之后又换过纪元（本次提交过、被取消还是竞争失败都已无关）                                            | 放弃本次，然后走「采用新纪元」                                             |
| `Absent`、`Unknown`（含各把钥匙都认证不过、受信封装还读不到）                                                                               | 任意                       | 不能确定                                                                                            | 等待（`VAULT_EPOCH_PENDING`），钥匙不删                                    |
| 已认证但与本机已提交的事实矛盾：`step ≥ CLAIMED` 而外层 `e = to_e` 却是别的 VK；VK_t 认证通过但 `rv` 或 `rpk` 不是本次的；外层 `e < from_e` | 任意                       | 不该出现（纪元号不复用）                                                                            | 等待并标 `VAULT_INTEGRITY`，钥匙不删；用户可以重置（§6.0.6 `recovery_op`） |

- **两台同时更换**：都读到 `ehi = k`、都选 `t = k + 1`，第 2 步的清单 CAS 只有一个成功。失败的一方进入判定：获胜方还没切换时是「失去占位」，已经切换时是「竞争失败」，两种都放弃本次（后者再采用获胜方的纪元）；它的封装从未上传（第 1 步只进发件表，`step ≥ CLAIMED` 才上传）。所以 `v/w/<t>/…` 与 `v/r/<t>.…` 只由占位成功的那次操作写出，CAS 0 的 409 不会把别人的钥匙当成自己的成功。
- **占位期间**：其他成员不批准新电脑、不接受恢复码加入（§6.4 与下表，`VAULT_RECOVERY_CHANGE_BUSY`），所以第 3～4 步之间成员集合不变；第 3 步的重读只兜住占位之前刚合并进来的成员。
- **取消占位**（USER，任一成员）：占位满 `CHANGE_CLAIM_TTL`（`next.at` 起，按本机时钟）之后**允许**用户手动取消；没人取消就一直占着（设置页 `VAULT_RECOVERY_CHANGE_PENDING`）。界面显示发起电脑与时间并要求确认 → CAS 写 `v/m`：要求 `next.cid` 不变，`next = null`，`ehi` 不变。发起方以后醒来，判定为「失去占位」而放弃。使用记录 `RECOVERY_CHANGE_CANCEL`。

**首次生成恢复码**（`CREATE`；USER，`sstate = ACTIVE`，清单 `rv = 0`）与**补输入恢复码**（`INPUT`；USER，`rauth_pending = 1`）：两者都只改清单的恢复认证字段、不换纪元，共用一套步骤与判定。「目标」= 本次要写进清单的 `(rpk, rv, rauth)`：`CREATE` 是 `(rpk(R), 1, K_rauth(S))`；`INPUT` 是 `(清单现有的 rpk, 清单现有的 rv, K_rauth(S))`。

```text
0  解析或生成 R（CREATE：R ← 随机，显示恢复码，用户输入最后一组确认；INPUT：解析用户输入的恢复码）；派生 rsk、rpk(R)、K_rauth(S)
   observe(v/m)（在用 VK）为 Authenticated，且：
     CREATE：rv = 0、next = null；INPUT：rauth = null、next = null、rpk(R) = 清单的 rpk（不等 → VAULT_RECOVERY_CODE_MISMATCH）
   不满足 → VAULT_RECOVERY_CHANGE_BUSY；Absent / Unknown → 稍后再试（这一步还没有任何持久状态）
1  落盘：keyring 加入 rauth(S, 目标 rv)
   一个写事务（登记）：vault_epoch_change ← (kind, cid, S, from_e = to_e = 在用纪元 e, 目标 rv, 目标 rpk, vk_fp = NULL,
     fp(K_rauth), PREPARED)；vault_outbox ← v/r/<e>.<目标 rv>（用在用的 VK_e 与目标 rpk 封装，带 mac），cid = 本次
     （step = META_DONE 之前不上传）
   R、rsk 只留在这次界面会话的内存里（第 3 步核对用），会话结束或第 4 步完成即清零；从不落盘
2  CAS 写 v/m：要求云端 e、rv、rpk 与第 0 步读到的相同，rauth = null（CREATE 还要求 rv = 0），next = null；写入目标，ver + 1
   成功 → 写事务 step = META_DONE；其余（包括 409）→ 判定
3  上传 v/r/<e>.<目标 rv>：CAS 0；409 → 「恢复封装冲突」；内存里还有 R 时，冲突之后再做一次「核对恢复码」的第 2～4 步
4  一个写事务：vault_meta 的 rpk、rv、rauth_fp、rauth_pending = 0；第 3 步是本机写成功的（或冲突后核对通过）→ recovery_checked_json = {S, e, 目标 rv, vk_fp, 那份 v/r 的摘要}；
   重做本机 LK 封装；删除 vault_epoch_change 行；清零 R、rsk
```

**判定（`CREATE` / `INPUT`）**，`observe(v/m)` 的 `ctx` 是在用状态（`keys` = 在用的 VK，`trust` = `vault_devices`，`hw` = 在用清单）；「在用纪元」各行都要求 `CURRENT`，`STALE` 归入「不能确定」：

| `observe(v/m)`                                                                                           | 本机 `step` | 结论                                          | 动作                                                                       |
| -------------------------------------------------------------------------------------------------------- | ----------- | --------------------------------------------- | -------------------------------------------------------------------------- |
| 在用纪元，清单的 `rauth`、`rpk` 等于目标                                                                 | 任意        | **本次已提交**（之后 `ver` 被合法推进也一样） | `step = META_DONE`，从第 3 步继续（重传同一份 `v/r` 明文，幂等）           |
| 在用纪元，还没写入目标：`CREATE` 是 `rv = 0`；`INPUT` 是 `rauth = null` 且 `rpk` 等于目标；`next = null` | `PREPARED`  | 还没提交                                      | 重做第 2 步                                                                |
| 在用纪元，同上但 `next` 非空                                                                             | `PREPARED`  | 有换纪元占位                                  | 等待（占位成功后会换掉 `rpk`，落到下一行）                                 |
| 在用纪元，`rpk` 不是目标（别人先生成、或恢复码已被更换）                                                 | 任意        | 本次没有生效（已认证的证据）                  | 放弃：只删本次登记的 `K_rauth`；本操作从不登记 VK，所以不会碰在用的 VK     |
| 外层 `e` 大于在用纪元（受信封装认证）                                                                    | 任意        | 之后换过纪元                                  | 放弃本次，走「采用新纪元」                                                 |
| `Absent`、`Unknown`                                                                                      | 任意        | 不能确定                                      | 等待，钥匙不删；用户可以重置（§6.0.6 `recovery_op`）                       |
| 已认证但与本机已提交的事实矛盾（`step = META_DONE` 而清单显示还没写入目标、`rpk` 仍是目标）              | `META_DONE` | 不该出现                                      | 等待并标 `VAULT_INTEGRITY`，钥匙不删；用户可以重置（§6.0.6 `recovery_op`） |

- **不会留下「清单说有恢复码、云端却没有恢复封装」的终态**：发起方每次启动都从 `META_DONE` 补传；发起方永远不回来时，由下面的「补写恢复封装」兜底。
- **补写恢复封装**（任一成员，后台）：在用纪元的清单 `rv ≥ 1`、`rauth` 非空、`rpk` 非空，而 `observe(v/r/<e>.<rv>)` 为 `Absent` 已满 1 小时 → 用清单里的 `rpk` 与 `rauth`、本机在用的 VK_e 写一份（新临时钥匙，生成进发件表后 CAS 0）；409 → 按「恢复封装冲突」处理。按算法写出的封装彼此等价（字节不同，因为临时钥匙不同）。
- **恢复封装冲突**（CAS 0 写 `v/r/<e>.<rv>` 遇 409；适用于上面第 3 步、补写、§6.5 建新空间）。成员手里没有恢复私钥 `rsk`（除非用户这次正在输入恢复码），也没有对方的临时私钥，所以**解不开**别人写的恢复封装，只核对不需要私钥的部分：
  1. 读到的明文与本条发件记录的明文逐字节相同 → 成功（本次重传，幂等）。
  2. 否则：外层字段合法（§4.5.1），`e`、`rv` 与键一致，`rpk` 等于清单的 `rpk`，且 `mac` 用本机的 `K_rauth(S)` 验证通过 → 接受为「**已有一份恢复封装**」，本条标 `DONE`。这只证明写入者持有 `K_rauth(S)`（同一空间里的成员，ADR-020 §5.8：同空间换纪元时全部成员可信），**不等于「恢复已核对」**：封装里的钥匙对不对，只有持恢复码的人才能核对（下面的「核对恢复码」）。
  3. `mac` 验不过或字段不合 → 等待并标 `VAULT_INTEGRITY`，不覆盖；修复走「核对恢复码」。

**核对恢复码**（USER，`sstate = ACTIVE`，清单 `rv ≥ 1`；设置页入口「核对恢复码」）。「已有恢复封装」与「恢复已核对」是两个状态。核对证据记在 `vault_meta.recovery_checked_json` = JCS `{space, e, rv, vk_fp, doc}`（`doc` = 核对时那份 `v/r` 外层明文的 SHA-256 hex）。**只有**与当前 `(space_id, epoch, rv, vk_fp)` 完全相同时才算「已核对」；空间、纪元、恢复版本或在用 VK 任一变化即失效（换空间保留原恢复码、经成员封装采用新纪元，都不等于核对过新的恢复封装）；本机以后读到同一个 `v/r` 键而外层明文的 SHA-256 不等于 `doc`，也清掉它。不是「已核对」时设置页显示 `VAULT_RECOVERY_UNVERIFIED`（「恢复码还没有在这台电脑上核对过」），不显示「已验证」。

核对分两个接口，修复必须由用户在第二步明确确认（§8.3）：

```text
POST /recovery/verify {code}:
1  解析恢复码 → R；rpk(R) = 已认证在用清单的 rpk，否则 VAULT_RECOVERY_CODE_MISMATCH；派生 rsk、K_rauth(S)
2  读 v/r/<e>.<rv>（e、rv 取已认证的在用清单），记下修订号 N:
     404     → result = missing
     读不到   → 稍后再试
3  来源认证（mac）与内容核对（rsk 解封装，§6.0.2）:
     解出的钥匙 = 在用的 VK_e      → result = checked；一个写事务记 recovery_checked_json（doc = 这份明文的摘要）
     mac 通过但解不开或钥匙不同    → result = wrong_key（已证实写错）
     mac 不通过或字段不合          → result = damaged（来源未认证）
4  返回 {result, observed: {space, e, rv, revision: N}}；清零 R、rsk；使用记录 RECOVERY_VERIFY

POST /recovery/repair {code, space, e, rv, revision}（只在 verify 返回 missing / wrong_key / damaged、用户点了「用本机重写」之后调用）:
1  重新解析恢复码并核对 rpk（服务端不保留 R）
2  前置条件：已认证在用清单的 (space_id, epoch, rv) 等于请求里的；重读 v/r/<e>.<rv> 的修订号等于 revision（missing 时仍是 404），
     且重做第 3 步的结论仍是 missing / wrong_key / damaged 之一 → 继续；任一不符 → VAULT_RECOVERY_STATE_CHANGED（界面重新核对）
3  非 missing：以修订号 revision 条件删除；然后用在用 VK_e、rpk、K_rauth 写一份新的（新临时钥匙，CAS 0）；
     409（别人刚写）→ VAULT_RECOVERY_STATE_CHANGED
4  成功 → 一个写事务记 recovery_checked_json（doc = 新写的这份）；使用记录 RECOVERY_REPAIR；清零 R、rsk
```

- `damaged` 是未认证的文档：只提示、不自动处理；用户确认后才删除重写（§6.0.4 第 5 条的用户依据）。`wrong_key` 已经由恢复码证实写错，同样要用户确认，界面措辞不同（「恢复封装内容有误」）。
- 修复要求本机仍持有正确的在用 VK。全部成员都不在了时，错误的恢复封装无法修复，恢复码也就救不回同步条目；这在 ADR-020 §5.8「同空间全部成员可信」的边界之内，本文不另设机制。仍有可用成员时，也可以直接「更换恢复码」建立新纪元。
- 本机自己写出并上传成功的恢复封装（`CREATE` / `INPUT` 第 3 步、修复第 3 步）同样记 `recovery_checked_json`（本机就是写入者，内容由本机生成）。

**用恢复码加入**（新电脑，已加入同步空间 S；`join_via = RECOVERY`）：

```text
1  sync::require_level(2)（§5.5）；解析恢复码 → R；派生 rsk、K_rauth(S)
   读 v/m 的外层 e（只用来决定列哪个前缀，未认证，不改任何状态）；以字面前缀 <D>/v/r/<e>. 列举（§4.5）
   对每一份：先验 mac，再用 rsk 解出候选 VK；用候选 VK 认证 v/m（此时还没有任何本机上下文，认证只靠这把 VK）：
     认证通过，rpk = rpk(R)，rv 与这份封装一致，next = null → 选定这把 VK_e 与这份清单 M
     认证通过但 next 非空 → VAULT_RECOVERY_CHANGE_BUSY，稍后再试
   都不成 → VAULT_RECOVERY_NOT_FOUND（读不到时是「稍后再试」）；这一步还没有任何持久状态
   界面列出 M 的成员（名字、机器号）与纪元请用户确认
2  生成身份（若没有）；VK_e、K_rauth(S) 落盘
   一个写事务（登记，在发布任何东西之前）：
     vault_meta ← (sstate = JOINING, join_via = RECOVERY, space_id = S, epoch = e, vk_fp, rauth_fp)
     vault_trust_basis(JOIN, S, M 的外层 e, M.ver)；vault_trust(JOIN)：M.members → TRUSTED，M.revoked → REVOKED（完整公钥与 site）
     ——用户刚确认过的这份已认证清单，就是续做的信任依据与高水位
   清零 R、rsk
3  CAS 合并清单加入自己（by = null，via = recovery，带本机 site）
4  续做（observe(v/m)；ctx.keys = VK_e，ctx.trust = JOIN 范围，ctx.hw = (S, M.e, M.ver)）:
     CURRENT 或 ADVANCED，本机在 members 里  → 一个写事务：sstate = ACTIVE、join_via = NULL；vault_devices 按这份清单（全部 MANIFEST、
                                              自己 SELF）；manifest_ver、rpk、rv、rauth_fp 取这份清单；删除 JOIN 范围的 vault_trust；
                                              ADVANCED → 同一事务按 §6.6 采用；
                                              recovery_checked_json = {S, M.e, M.rv, fp(VK_e), 第 1 步选定那份 v/r 的摘要}
                                              （核对的是加入时那一份；之后采用了新纪元，它按上面的规则自然失效）
     CURRENT，不在 members 里，next = null  → 重做第 3 步
     CURRENT，next 非空                     → 等待（换纪元占位期间不接受恢复码加入）
     STALE、Absent、Unknown                 → 等待
```

**采用新纪元**（任一成员；读到外层 `e` 大于在用纪元的 `v/m`、`v/i`，或更换的发起方第 5 步）：

```text
a  读 v/m（外层 e = t）；
   发起方：钥匙 = 登记的 VK_t（vault_epoch_change.vk_fp）；读得到 v/w/<t>/<自己> 时按 §4.6 的自封装规则核对，解出的必须等于它
   其他成员：读 v/w/<t>/<自己>，fpk 按 §4.6 核对；解出 VK_t，落盘进 keyring
   用 K_meta(t) 认证 v/m，要求 t ≤ ehi、本机在 members 里
   读不到给自己的封装 → 状态 VAULT_EPOCH_PENDING，退避重试；期间本机照常使用密钥，上传遇到较新纪元的指针就停在那一条
   清单的 rauth 与在用的不同 → 落盘进 keyring（发起方已有）
b  一个写事务：
     vault_meta：epoch = t，vk_fp = fp(VK_t)，manifest_ver、rpk、rv、rauth_fp；lk_rotate_rv = 清单的 rv（待轮换，见下）
     vault_outbox 里 e < t 的 PENDING 文档全部 VOID（正文地址进回收队列）
     补发：每个 vault_sync 行，s = active 且正文可得、或 s ∈ {deleted, detached} → 按纪元 t、原 vrev 重新生成文档进 vault_outbox
           （deleted/detached 只有指针）；对应的 vault_own_writes.uploaded = 0
     发起方：删除 vault_epoch_change 行
     不分配、不吸收 HLC（vrev 全部不变）
c  提交后：keyring 删除不再被引用的 vk 与 rauth（§3.2）；执行下面的「待轮换 LK」
```

- 补发用 §6.3 的规则：云端已有纪元 `t` 的指针且 `r ≥` 本机 → 不写（正文也不传，§6.3「正文先看指针」）；云端仍是旧纪元 → 同 `vrev` 跨纪元替换。所以每个成员都可以补发，先到的写入，后到的只读一次指针；离线成员在旧纪元写下的自有版本，由它自己采用新纪元时重新上传，按 `vrev` 正常胜出。
- 旧纪元的指针在采用之后一律不接受（§6.2 第 2 步）：持旧恢复码的人能解开旧纪元的 VK，所以这些指针不可信。

**待轮换 LK**（ADR-020 §5.8：更换恢复码时每台电脑轮换 LK）。采用事务把 `vault_meta.lk_rotate_rv` 置为新 `rv`，这个标记就是「本机换码还没做完」的持久记录：

- 标记非空时，采用事务提交之后、以及每次宿主启动时，执行一次 §4.4 的 LK 轮换。轮换事务在同一事务里重做 LK 封装（用在用的 `rpk` 与 `rauth`），并把 `lk_rotate_rv` 置 `NULL`。轮换失败或崩溃 → 标记仍在，下次再做（每次生成新的 LK 版本，§3.2）。
- 标记非空期间，本机写入照常用在用 LK（I6 仍然成立，轮换会把它们一起重新加密）。设置页显示 `VAULT_LK_ROTATE_PENDING`；本机不报告「换码已完成」。
- 轮换之前又采用了更新的纪元 → 标记改成更新的 `rv`，轮换一次就够。

**其他动作**：

| 动作                                                   | 步骤                                                |
| ------------------------------------------------------ | --------------------------------------------------- |
| **撤销时输入**                                         | §6.5 发起方「建新空间」；跳过则 `rauth_pending = 1` |
| **用恢复码打开备份**（换了电脑或用户、keyring 解不开） | 见下                                                |

**用恢复码打开备份**：结果是一个合法的「只有本机值」状态：与用户关闭同步（§5.5）落在同一个 `OFF`，但没有停用的同步引用、也没有身份，之后按 §5.5「重新打开同步」的最后一行重新加入。

```text
1  解析恢复码；读恢复出来的库里的 vault_meta.lk_wrap_json；rpk 与 rpk(R) 相符；
   lk_ver = vault_local.lk_active（§4.4，不等 → VAULT_RECOVERY_NOT_FOUND）；用其中 space 派生 K_rauth，先验 mac 再解出 LK
2  落盘：新建 keyring = {v: 1, lk: [这一版 LK], id: null, vk: [], rauth: []}（覆盖解不开的旧文件）
3  一个写事务：
     vault_meta ← (sstate = OFF, space_id、epoch、jid、join_expires_at、join_via、rpk、rv、vk_fp、rauth_fp、lk_rotate_rv、recovery_checked_json = NULL,
                   manifest_ver = 0, rauth_pending = 0；lk_wrap_json 保留：它封装的就是这一版 LK，用同一个恢复码仍能打开以后的备份)
     清空 vault_devices、vault_own_writes、vault_outbox、vault_rekey、vault_rekey_items、vault_epoch_change、vault_trust、vault_trust_basis、
          vault_purge_tasks、vault_body_gc（都属于原来那台电脑的身份与空间成员资格）
     SYNCED 条目改 DETACHED；vault_sync 保留（I5，以后重新加入时仍是回放防线）
     使用记录 BACKUP_OPEN
```

- 第 2 步之后、第 3 步提交之前崩溃：库仍引用旧的同步钥匙，启动检查（§3.2）报 `VAULT_UNAVAILABLE`，界面仍提示「用恢复码打开」；再做一次，第 2 步写出同样的 keyring，结果相同。
- 提交之后退出再打开：`sstate = OFF` 只要求 `lk_active` 在 keyring 里（§3.2 的表），本机值照常可用。重新加入走 §6.4 的「加入」或上表的「用恢复码加入」（生成新身份）。

**LK 封装的重做条件**（任一发生就重做，ADR-020 §5.8）：空间变化、拿到当前空间的 `K_rauth`、`lk_active` 变化、`rv` 变化。重做写在引起它的那个事务里（§4.4 的轮换事务、`CREATE` 第 4 步、补输入、接收清单的事务）；采用新纪元引起的重做由「待轮换 LK」的轮换事务完成。`rauth_pending = 1` 期间不能重做：轮换 LK 或批准新电脑时界面提示「先输入恢复码，否则之后的备份暂不能用恢复码打开」；`lk_wrap_json` 保留旧的（只对 `lk_ver` 未变的备份有效）。

### 6.7 运行器

**启动顺序**（宿主进程内；`fail_reason` 见 §5.4）：

```text
0  入口：Agent 或 User 调 run(grant, session, extra_args)
1  校验（无副作用）：§5.2 七条；extra_args（§6.11）；并发 < RUN_CONCURRENCY；写入防线检查 extra_args
   confirm_each = 1 → 写事务插 vault_runs(WAITING_USER) + 使用记录 RUN_CONFIRM_ASKED；返回 waiting_user；
       用户点「运行」后从 1 重新校验（授权版本变了 → DENIED/GRANT_CHANGED）
2  写事务：vault_runs(STARTING, grant_digest, dir_path, dir_state = PLANNED 或 NONE)（每次确认的运行更新第 1 步那一行）+ 使用记录 RUN_START；提交失败 → 拒绝
   ── 此前没有任何明文离开密钥库 ──
3  解密绑定的条目（只这些）。file 类：CreateDirectoryW(dir_path) 带受保护 ACL（同 §3.2）；
   逐个 CreateFileW(CREATE_NEW) 写入、FlushFileBuffers、关闭；失败 → 删目录里已写的文件与目录 → 写事务 FAILED(DIR_*) → 返回
   写事务 dir_state = PRESENT
4  环境（§6.11）；工作目录钉住（§6.11）
5  CreateJobObjectW + JOBOBJECT_EXTENDED_LIMIT_INFORMATION{ KILL_ON_JOB_CLOSE }（不设 BREAKAWAY_OK）
   InitializeProcThreadAttributeList(2 个属性)：PROC_THREAD_ATTRIBUTE_JOB_LIST = [job]、
   PROC_THREAD_ATTRIBUTE_HANDLE_LIST = [stdin 读端(NUL), stdout 写端, stderr 写端]
   CreateProcessW(lpApplicationName = interpreter 或 program, 命令行 §6.11, CREATE_SUSPENDED | CREATE_NO_WINDOW |
                  EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT, 环境块, 钉住的工作目录)
   任一步失败 → 关 job；删私有目录；写事务 FAILED(JOB/CREATE_PROCESS) → 返回。不得退回「先建进程再 AssignProcessToJobObject」
6  取出生标识（写法同派单 process.rs）；写事务 RUNNING(pid, birth, started_at)；
   失败 → TerminateJobObject；删目录；写事务（再试一次）FAILED(BIRTH_RECORD)
7  ResumeThread
8  读管道 → 遮罩器（§6.8）→ 输出环形缓冲；主进程退出后再等至多 PIPE_GRACE 让后代释放管道，然后 TerminateJobObject
   超时（timeout_s）→ TerminateJobObject → TIMEOUT；取消 → TerminateJobObject → CANCELLED
9  关 job；删私有目录（失败 → dir_state = REMOVE_FAILED）；写事务：终态、exit_code、out_bytes、ended_at、dir_state + 使用记录 RUN_END
```

**宿主启动时的回收**（单实例，`native/host/src/single_instance.rs`；上一个宿主的 Job 句柄已随进程关闭，`KILL_ON_JOB_CLOSE` 已结束其中全部进程）：

| 崩溃发生在     | 库里看到的                        | 处置                                                                                            |
| -------------- | --------------------------------- | ----------------------------------------------------------------------------------------------- |
| 第 2 步提交前  | 没有这条运行                      | 无事可做（没有明文离开过）                                                                      |
| 第 2～3 步     | `STARTING`，`dir_state = PLANNED` | 删 `dir_path`（可能有部分文件）；`INTERRUPTED`；`dir_state = REMOVED` 或 `REMOVE_FAILED`        |
| 第 3～6 步     | `STARTING`，`PRESENT`             | 进程若已创建，已随 Job 关闭被结束（挂起中也一样，因为创建时就在 Job 里）；删目录；`INTERRUPTED` |
| 第 6 步之后    | `RUNNING`                         | 同上                                                                                            |
| `WAITING_USER` | —                                 | `INTERRUPTED`（没有明文离开过）                                                                 |
| 任何时候       | `REMOVE_FAILED`                   | 每次启动与每小时重试删除；界面显示路径                                                          |

`RUN_DIR` 下有、但 `vault_runs` 里没有 `PLANNED`/`PRESENT`/`REMOVE_FAILED` 记录的目录：不动，只在诊断里列出（第 2 步之前不会创建目录）。

项目已永久删除的运行行（§3.3 保留的 `PLANNED`/`PRESENT`/`REMOVE_FAILED`）照上表处理，不因项目不在而跳过；目录删掉后按 §6.13 删行。

**输出缓冲**：每个运行一个 `OUTPUT_RING` 字节的环，存的是遮罩并解码之后的 UTF-8 文本（§6.8）；每次写入记全局字节偏移，满了从头部按整个 UTF-8 字符淘汰，所以「环起点」总在字符边界上。读取 `since = s`：

| 情形                                 | 返回                                                                                                                                                                                                                                                                                                |
| ------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `s` 大于当前末尾                     | `INVALID_ARGUMENT`（`reason = SINCE_AHEAD`）                                                                                                                                                                                                                                                        |
| 一般                                 | `from = max(s, 环起点)`，`s` 落在一个字符中间时取下一个字符边界；`end = min(当前末尾, from + 上限)`，再退到字符边界（MCP 上限 `OUTPUT_CHUNK`，CLI 不限）；返回 `[from, end)` 的文本，`next = end`（本次实际交付的末尾，不是当前末尾），`dropped = max(0, 环起点 − s)`，`truncated = end < 当前末尾` |
| 运行结束满 `OUTPUT_KEEP`，缓冲已释放 | `output = ""`，`released = true`，`next = vault_runs.out_bytes`（最终末尾），`dropped = max(0, out_bytes − s)`                                                                                                                                                                                      |

### 6.8 遮罩

- **输入**：运行注入的全部值（`env` 与 `file` 的字节）。模式集合 `M`：每个值的原文（任意长度 ≥ 1，**含其中的 CR、LF**）；长度 ≥ `MASK_MIN` 的值的编码片段（§6.9 的「编码片段」）中长度 ≥ `MASK_MIN` 的；多行值按 CR、LF 切开后长度 ≥ `MASK_MIN` 的行。全部按字节，构造成一个 Aho–Corasick 自动机（最左最长匹配）。stdout 与 stderr 各一个遮罩器实例。
- **第 1 段：匹配（跨行界）**。对输出字节流做最左最长替换，每个匹配换成 `[REDACTED]`；结果必须与「把整个流一次读完再替换」相同，**不按行界切、也不按管道每次读到的分段切**。流式做法：设 `d` = 已读字节里最长的、同时是 `M` 中某个模式前缀的后缀长度（自动机当前状态的深度）；只有这个后缀之前、且不属于任何「还可能延伸成更长或更靠左匹配」的字节，才交给第 2 段。所以第 1 段最多扣住「最长模式的长度 − 1」个字节；EOF（或主进程退出后的 `PIPE_GRACE` 结束）时全部定案放出。
- **第 2 段：行长保护（在替换之后）**。以 LF、CR 任一为行界（单独的 CR 也算，CRLF 是两个行界）。一行（替换之后、不含行界）超过 `LINE_MAX` → 这一行放出 `[输出行超限，已隐藏]` 加行界，丢掉到下一个行界为止的内容；EOF 时剩余部分照同样规则放出（不加行界）。
- **第 3 段**：放出的字节按 UTF-8 解码进输出环，非法序列换 U+FFFD。
- 遮罩在进入输出环**之前**完成，输出环、CLI、MCP 看到的都只是遮罩后的字节。第 1 段扣住的字节只在遮罩器内存里，不进任何缓冲、日志或诊断。
- 不承诺（ADR-020 不承诺 1）：值被拆在 stdout 与 stderr 两条流里、被程序改写（换行风格转换、压缩、加密、逐字插入别的字符）时不遮。
- 验收（WI-03）：各行都短于 `MASK_MIN` 的多行值整体输出被遮；CRLF 值、只含孤立 CR 的值整体输出被遮；同一个值被拆在两次管道读取里（每个切分位置都试）被遮；两个值重叠、相邻；值后面紧跟一个与它共享前缀的较长输出；EOF 时正好停在某个模式的前缀上；超过 `LINE_MAX` 的行里含值。

### 6.9 写入防线

**编码片段** `enc(v)`（遮罩与防线共用；`v` 是值的字节）：

```text
对 a ∈ {0, 1, 2}:
  s = base64( a 个 0x00 ‖ v )，去掉末尾的 "="
  去掉开头 [0, 2, 3][a] 个字符（这些字符混入了前面未知的字节）
  若 (a + len(v)) mod 3 ≠ 0：再去掉最后 1 个字符（混入了后面未知的字节）
  得到标准片段 s 与 URL 安全片段 s.replace('+','-').replace('/','_')
另加：hex 小写、hex 大写、百分号编码（RFC 3986 未保留字符 A-Z a-z 0-9 - _ . ~ 原样，其余每字节 %XX 大写）
去重；与原文相同的去掉
```

**模式集合**（防线）：对每个装载的条目：

- 值是 UTF-8 文本（`env`，或 `binary = 0` 的 `file`）且长度 ≥ `GUARD_FULL_MIN`：原文，加 `enc(v)` 里长度 ≥ `GUARD_FULL_MIN` 的片段。
- 多行值：按 CR、LF 切开，长度 ≥ `GUARD_LINE_MIN` 且不匹配 `^-----(BEGIN|END) [A-Z0-9 ]+-----$` 的行（只要原文，不做编码）。
- `binary = 1` 的条目不装载。

**装载与容量**：条目按 `(last_used_at DESC NULLS LAST, updated_at DESC, id)` 排序，逐个整体装入（一个条目的全部模式要么都装、要么都不装），累计模式字节 ≤ `GUARD_BYTES_MAX` 且模式数 ≤ `GUARD_PATTERNS_MAX`，装不下的跳过、继续试下一个；然后按同样规则装旧值（`GUARD_OLD_KEEP` 之内被改掉或删掉的值，只在内存）。设置页显示「已覆盖 N / M 条」。

**构建与替换**：后台线程按上面的集合构建 Aho–Corasick 自动机，建好后用一次原子指针替换；构建期间旧自动机继续服务。条目提交（§6.1、§6.2）后发重建信号，连续信号合并。WI-04 量测新旧并存时的峰值内存，并覆盖「新值已提交、重建未完成」的窗口（此时新值尚不受防线保护；这是已知窗口，不超过一次重建时长）。

**检查点**：服务层每个会写入文字的入口，在进入 `run_write` 之前调用 `guard::check(&[(字段名, 文本)])`；命中 → 返回 `SECRET_VALUE_IN_TEXT`，不开事务、不写回执、不推进版本、不产生事件。入口清单由 WI-04 登记成一张表，守卫扫描服务层所有带文字参数的写入口，没登记即红。至少包括：任务标题、描述、验收项、阻塞原因、等待说明、取消原因；进度；记录；评审请求与提交的意见；交接；项目更新；知识条目（标题、正文、摘要、适用范围、标签）；`atm_end` 摘要；密钥库自己的申请理由、`argv` 与追加参数。

**密钥库不可用**：自动机为空，检查一律通过，设置页显示防线未生效（ADR-020 §3.7）。

### 6.10 授权摘要 `def_digest`

`def_digest = hex(SHA-256(JCS(D)))`，`D` 是：

```json
{
  "v": 1,
  "project": "<项目 ID>",
  "name": "<授权名>",
  "program": "<绝对路径>",
  "interpreter": "<绝对路径> | null",
  "argv": ["…"],
  "cwd": "<cwd_rel>",
  "env": { "<名>": "<值>" },
  "bindings": [{ "item": "<条目 ID>", "env": "<变量名>", "as": "env | file" }],
  "allow_extra_args": 0,
  "confirm": 0,
  "session": "<会话 ID> | null",
  "expires_at": "<RFC 3339> | null",
  "timeout_s": 600
}
```

- 布尔一律 0/1 整数；`argv` 保持顺序；`bindings` 按 `env` 的大写形式排序；路径就是存储的字符串，不再规范化。
- **含授权名**：ADR-020 §3.2 把名字列为权限字段（它是 Agent 选择授权的键），改名必须回到待批准。不含 `status`、`from_request`、时间戳、条目的名字与值（条目改值不影响授权，ADR-020 §3.2）。
- 验收（WI-03，字段变异）：`D` 的每个字段（含 `name`、`interpreter`、`bindings` 的每个子字段）单独改一次，`def_digest` 都变、授权都回到 `NEEDS_APPROVAL`；改 `status` 与条目的值不变。

### 6.11 程序、参数、环境与工作目录

**程序解析**（保存授权时，USER；运行时不再解析）：

```text
输入含 \ 或 / → GetFullPathNameW 得绝对路径，文件必须存在
否则 → 宿主当时的 PATH 依次找；输入没有扩展名时依次试 PATHEXT 的每一项；取第一个存在的文件
扩展名（不分大小写）:
  .exe .com → 直接启动；interpreter = NULL
  .cmd .bat → interpreter = GetSystemDirectoryW() + "\cmd.exe"（文件必须存在）
  其他 → SECRET_COMMAND_INVALID（reason = UNSUPPORTED_EXTENSION；fix：把解释器设为程序，脚本放进参数）
```

**命令行**：

- 直接启动：`crt_quote(program)` 后接每个参数的 `crt_quote`（`native/dispatch/src/launch.rs:180` 的规则），空格分隔。
- 批处理：`cmd.exe /d /s /c ""<program>" <参数…>"`，`lpApplicationName` = `interpreter`。批处理的约束（ADR-020 §3.2，r3）：
  - 不允许追加参数（`allow_extra_args` 对批处理只能是 0，保存时校验）。
  - 每个固定参数非空，且只含 `A-Z a-z 0-9 _ - . : / \ @ +`。
  - 程序路径不含空格、`"` `%` `!` `^` `&` `|` `<` `>` `(` `)` `,` `;` `=`、换行与 NUL（ADR-020 §3.2 原文「程序路径同样不得含这些字符」）。`C:\Program Files\…\pnpm.cmd` 这类路径因此在保存时被拒，`fix` 照 ADR：改用 `.exe`（例如程序设为 `node.exe`，把 `pnpm.cjs` 的路径放进参数；直接启动的参数可以含空格），或把命令写进一个放在不含空格路径下的脚本。r1 曾提议放宽空格与括号，评审认为理由成立，但它改变了 ADR 已批准的合同，本文按 ADR 写，放宽与否待用户拍板（§11）。
  - 校验器新写，不复用 `cmd_quote`（`launch.rs:168-176` 的裸字符集含 `=`、不含 `@` `+`，且不合格时会加引号而不是拒绝）。
- 追加参数（只对直接启动）：每项 ≤ 4,096 字节、不含 NUL，过写入防线；按 `crt_quote` 拼接。

**环境**：

```text
env = 宿主进程环境
删除：名字在派单的清理清单里的（ATM 自己的变量与会把会话串到宿主的 Claude 变量，与派单共用一份）
加上 vault_grants.env_json
加上绑定：as = env → 名 = 值（UTF-8）；as = file → 名 = 私有文件的绝对路径
```

- 名字按 `ENV_NAME` 校验；普通变量与绑定的名字合起来不分大小写不得重复（保存时校验）。
- 保留名不得出现在普通变量与绑定里：`PATH`、`PATHEXT`、`COMSPEC`、`SYSTEMROOT`、`WINDIR`、`TEMP`、`TMP`、`USERPROFILE`、`APPDATA`、`LOCALAPPDATA`、`HOMEDRIVE`、`HOMEPATH`，以及派单清理清单里的全部名字与前缀（不分大小写）。
- 环境块按名字不分大小写排序后传给 `CreateProcessW`（Windows 的要求）。

**工作目录**：

```text
root = 发起会话 atm_begin(cwd) 所在、且属于该项目的 project_paths 行；没有 → 项目的主路径（is_primary = 1）；
       都没有 → PROJECT_PATH_UNBOUND
cwd_rel：相对路径；按 \ 与 / 切段；不得有空段、"."（整个值为 "." 除外）、".."、含 ":" 的段（ADS、盘符）
钉住：从 root 起逐段 CreateFileW(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)，
      任何一段是重解析点（链接、junction）→ SECRET_COMMAND_INVALID（reason = CWD）；
      持有全部句柄直到 CreateProcessW 返回（与 store 的路径钉住规则同一写法）
```

### 6.12 显示、复制、保存、导入导出

- **先记录后使用**：显示、复制、保存为文件、导出都先在一个写事务里插使用记录并提交；提交失败 → `VAULT_AUDIT_UNAVAILABLE`，不解密。
- **显示**：返回给界面后，界面 `REVEAL_SECONDS` 后遮回；值不进 React 状态之外的任何存储（不进 query 缓存的持久层）。
- **复制**（只限 `env` 与 UTF-8 文本 `file`）：宿主（不经 WebView）`OpenClipboard` → `EmptyClipboard` → `SetClipboardData(CF_UNICODETEXT)` → 注册并写入三种格式：`ExcludeClipboardContentFromMonitorProcessing`（任意 1 字节）、`CanIncludeInClipboardHistory`（DWORD 0）、`CanUploadToCloudClipboard`（DWORD 0）→ `CloseClipboard`。任何一步失败 → `EmptyClipboard`，返回 `VAULT_CLIPBOARD_UNAVAILABLE`。成功后记下 `GetClipboardSequenceNumber()`；`CLIPBOARD_CLEAR` 后或宿主正常退出时，序列号仍相同才 `EmptyClipboard`。
- **保存为文件**（`file` 类）与**导出为 .env**（`env` 类）：用户在系统对话框里选目标；目标路径（`GetFinalPathNameByHandleW` 之后）落在任何 `project_paths` 之内（按 `path_key` 前缀，`store` 的同一位置判断）→ `VAULT_EXPORT_PATH_REFUSED`；排他新建，已存在则拒绝。`.env` 写法：每行 `名=值`；值含空白、`#`、`"`、`'`、`\`、换行时写成双引号，内部 `\` → `\\`、`"` → `\"`、换行 → `\n`；`file` 类不进 `.env`，在结果里列出跳过的条目。
- **从 .env 导入**：逐行解析；空行与 `#` 开头的行跳过；允许 `export ` 前缀；`名=值`，名按 `NAME_MAX` 的字符集，不合格的跳过；值：双引号内识别 `\\` `\"` `\n` `\r` `\t`，单引号内原样，无引号时去掉首尾空白与行内 ` #` 之后的注释；同名后者胜出；超过 `ENV_MAX` 的跳过。先给预览（名字、长度、与已有条目同名的标出），用户确认后一个写事务写入；源文件不动。

### 6.13 清理与保留

系统任务 `vault.cleanup`（能力 System），宿主启动时与每小时各跑一次，每次一个写事务：

| 对象                                                                                  | 规则                                                                                                                                                                                                                                                                                          |
| ------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `vault_item_history`                                                                  | 删 `pinned = 0` 且早于 `HISTORY_KEEP` 的；然后 `pinned = 0` 的 `bytes` 之和仍超过 `HISTORY_BYTES_MAX` 时按 `created_at` 从旧到新删到不超过。删掉的行若被 `vault_own_writes.history_id` 引用，同一事务删那条自有写入记录（ADR-020 §5.7、不承诺 10）。`pinned = 1` 的不删，总量超限时设置页提示 |
| 墓碑与脱离标记（没有 `vault_items` 行、`s ∈ {deleted, detached}` 的 `vault_sync` 行） | 数量超过 `TOMB_SOFT_MAX` 时，取 `updated_at` 早于 `TOMB_PURGE_AGE` 的，从最旧起，取到数量会降到不超过为止，按下面的「墓碑清理」处理；没有可清的就全部保留、设置页提示                                                                                                                         |
| `vault_requests`                                                                      | `PENDING` 满 `REQUEST_TTL` → `EXPIRED`；终态满 30 天删除                                                                                                                                                                                                                                      |
| `vault_runs`                                                                          | 终态且 `dir_state ∈ {NONE, REMOVED}` 满 30 天删除；项目已永久删除的（§3.3），`dir_state` 变成 `REMOVED` 后立即删除；`REMOVE_FAILED` 重试删除目录                                                                                                                                              |
| `vault_audit`                                                                         | 早于 `AUDIT_KEEP` 或超过 20,000 条的最旧部分删除                                                                                                                                                                                                                                              |
| 云端旧正文                                                                            | §6.3 的回收队列（`vault_body_gc`），满 `BODY_GC` 删除                                                                                                                                                                                                                                         |
| 匹配器旧值                                                                            | 内存里满 `GUARD_OLD_KEEP` 移除，触发重建                                                                                                                                                                                                                                                      |

**墓碑清理**（R1-P1-08）。云端删除只针对「仍是本机要清的那一份」，先云端、后本机：

```text
1  选（cleanup 的写事务里）：每个候选建 vault_purge_tasks(item_id, space_id = 在用空间, vrev, s, next_try_at = 现在)，已有任务的不重复。
   vault_meta.sstate ≠ ACTIVE 时不建任务，直接做第 3 步的「云端已无」分支（同步没开，云端不归本机管）
2  云端（事务外，逐个 next_try_at 已到的任务）：读 <D>/v/i/<V> 与修订号 N
     404                                                     → 结果「云端已无」（本机删除的授权是本机的清理条件与匹配的任务，§6.0.4 第 4 条；404 只说明云端没有要删的）
     在用纪元、认证通过、内层 id / s / r 与任务完全相同         → DELETE，条件是修订号 N；成功或 404 → 「云端已无」；409 → 「停止」
     其他（r 较新、s 不同、别的纪元、不兼容、损坏、读失败）     → 「停止」
   「停止」时不删、不改用新读到的修订号再删（不复用 sync/src/space.rs:245 那种冲突后追最新修订号的删除）
3  本机（一个写事务）：
     「云端已无」：vault_sync 行仍是任务里的 (vrev, s) 且仍没有 vault_items 行 → 删 vault_sync 行，
                  删该条目 state ∈ {deleted, detached} 的 vault_own_writes 行（R4-P2-01：随墓碑生命周期，不因接受墓碑而删）；删任务
     「停止」：本机行已不是任务里的那一份（接收更新了它）→ 删任务；否则 next_try_at = 现在 + 24 小时，本机行不动
```

### 6.14 使用记录与允许字段

**动作**：`ITEM_CREATE`、`ITEM_UPDATE`、`ITEM_DELETE`、`ITEM_SYNC_ON`、`ITEM_DETACH`、`ITEM_RESYNC`、`ITEM_IMPORT`、`ITEM_EXPORT`、`ITEM_SAVE_FILE`、`ITEM_REVEAL`、`ITEM_COPY`、`GRANT_SAVE`、`GRANT_REVOKE`、`REQUEST_CREATE`、`REQUEST_APPROVE`、`REQUEST_REJECT`、`RUN_CONFIRM_ASKED`、`RUN_CONFIRMED`、`RUN_DENIED`、`RUN_START`、`RUN_END`、`DEVICE_APPROVE`、`DEVICE_JOIN`、`RECOVERY_CREATE`、`RECOVERY_CHANGE`、`RECOVERY_CHANGE_CANCEL`、`RECOVERY_VERIFY`、`RECOVERY_REPAIR`、`SYNC_RESET`、`ITEM_REPAIR`、`RECOVERY_INPUT`、`RECOVERY_JOIN`、`BACKUP_OPEN`、`LK_ROTATE`、`REKEY`、`SYNC_OFF`。`result` = `OK`、`REFUSED:<错误码>` 或 `FAILED:<fail_reason>`。

**允许字段**：密钥库服务产生的错误 `details`、幂等回执、日志行、使用记录，只能含这些类型的值：ID（ULID、`vdid`、`jid`）、条目名、授权名、状态与原因的枚举值、计数与字节数、错误码、时间。实现上全部经过一个只接受这些类型的结构（WI-02），不接受任意字符串；守卫⑤：每个错误分支、每种回执，用含哨兵字符串的输入（值、参数、理由、普通环境变量值）触发，断言输出里没有哨兵。

## 7. 错误码目录

### 7.1 Agent 可见（`domain/src/error.rs`，写法同现有表 `代码 => HTTP, 可重试, fix 种类`）

| 代码                               | 定义                  | 何时                                                                 | `details`（只用 §6.14 的允许字段）                                                                                                                                                                              |
| ---------------------------------- | --------------------- | -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SECRET_COMMAND_NOT_GRANTED`（新） | `409, false, Call`    | 授权不存在或 §5.2 第 1～4 条不满足                                   | `reason`：`NONE` / `REVOKED` / `NEEDS_APPROVAL` / `EXPIRED` / `SESSION` / `PENDING`（已有同名申请待批准）；`command`。`NONE` 时 `fix` 是一次可直接执行的 `atm_secret(op:"request", …)`；其余 `fix` 为 `AskUser` |
| `SECRET_COMMAND_INVALID`（新）     | `409, false, AskUser` | 程序或解释器不在、扩展名不支持、工作目录不合法、批处理参数不合格     | `reason`：`INVALID_PROGRAM` / `UNSUPPORTED_EXTENSION` / `CWD` / `BATCH_ARG`                                                                                                                                     |
| `SECRET_ITEM_MISSING`（新）        | `409, true, Wait`     | 绑定的条目不在或已删除（§5.2 第 5 条）                               | `reason`：`SYNCING`（`fix` 为 `Wait`）/ `DELETED`（`fix` 改为 `AskUser`）；`items`：条目名                                                                                                                      |
| `SECRET_RUN_LIMIT`（新）           | `429, true, Wait`     | 并发达到 `RUN_CONCURRENCY`                                           | `limit`                                                                                                                                                                                                         |
| `SECRET_RUN_NOT_FOUND`（新）       | `404, false, Reread`  | `run_id` 不存在，或不是调用方这个 Agent 在给出的会话里发起的（§8.3） | —                                                                                                                                                                                                               |
| `SECRET_REQUEST_LIMIT`（新）       | `429, false, AskUser` | 本项目待批准申请达到 `REQUEST_PENDING_MAX`                           | `limit`                                                                                                                                                                                                         |
| `SECRET_VALUE_IN_TEXT`（新）       | `422, false, Call`    | 写入的文字含已知密钥值（§6.9）                                       | `field`、`item`（条目名）；`fix`：把值换成 `vault:<条目名>`                                                                                                                                                     |
| `VAULT_UNAVAILABLE`（新）          | `503, false, AskUser` | DPAPI 自检失败或 keyring 解不开                                      | —                                                                                                                                                                                                               |
| `PROJECT_PATH_UNBOUND`（新）       | `409, false, AskUser` | 运行时项目没有任何绑定路径                                           | —                                                                                                                                                                                                               |
| `INVALID_ARGUMENT`                 | 现有                  | 授权不允许追加参数却给了 `args`；参数超限；`since` 超过当前末尾      | `reason`：`EXTRA_ARGS_NOT_ALLOWED` / `LIMIT` / `SINCE_AHEAD`                                                                                                                                                    |
| `PROJECT_LIFECYCLE_CONFLICT`       | 现有                  | 项目在回收站（§5.2 第 8 条）                                         | `reason`：`PROJECT_TRASHED`                                                                                                                                                                                     |
| `USER_AUTHORIZATION_REQUIRED`      | 现有                  | Agent 凭证调 §8.3 的用户路由                                         | —                                                                                                                                                                                                               |

### 7.2 只在界面出现（同一个错误码表，只由 User 路由返回）

| 代码                           | 定义                  | 何时                                                                               |
| ------------------------------ | --------------------- | ---------------------------------------------------------------------------------- |
| `VAULT_NAME_TAKEN`             | `409, false, AskUser` | 本机已有同名的未删除条目                                                           |
| `VAULT_ITEMS_FULL`             | `409, false, AskUser` | 达到 `ITEMS_LOCAL_MAX`                                                             |
| `VAULT_ITEM_TOO_LARGE`         | `422, false, AskUser` | 超过 `ENV_MAX` / `FILE_MAX` / `NOTE_MAX`，或 `env` 值含 NUL、不是 UTF-8            |
| `VAULT_SYNC_QUOTA`             | `409, false, AskUser` | 设为同步会超过 `SYNC_ITEMS_MAX` 或 `SYNC_BYTES_MAX`（`reason`：`ITEMS` / `BYTES`） |
| `VAULT_AUDIT_UNAVAILABLE`      | `503, true, Wait`     | 使用记录写不进去，拒绝显示、复制、导出、运行                                       |
| `VAULT_CLIPBOARD_UNAVAILABLE`  | `503, true, Wait`     | 剪贴板格式设置失败（§6.12）                                                        |
| `VAULT_EXPORT_PATH_REFUSED`    | `422, false, AskUser` | 导出目标在项目路径之内或已存在                                                     |
| `VAULT_RECOVERY_CODE_INVALID`  | `422, false, AskUser` | 恢复码格式或校验位不对                                                             |
| `VAULT_RECOVERY_CODE_MISMATCH` | `422, false, AskUser` | 补输入的恢复码与清单里的恢复公钥不符                                               |
| `VAULT_RECOVERY_STATE_CHANGED` | `409, false, AskUser` | 修复恢复封装时，清单或那份封装与核对时看到的不同（§6.6），重新核对                 |
| `VAULT_RECOVERY_NOT_FOUND`     | `404, false, AskUser` | 当前空间里没有这个恢复码能验过的封装                                               |
| `VAULT_JOIN_EXPIRED`           | `409, false, AskUser` | 加入申请超过 `JOIN_TTL`                                                            |
| `VAULT_JOIN_CHANGED`           | `409, false, AskUser` | 批准时重读的申请与显示时不同（§6.4）                                               |
| `VAULT_RECOVERY_CHANGE_BUSY`   | `409, true, Wait`     | 清单上有进行中的换纪元占位，或生成/更换恢复码的清单 CAS 输给了另一台电脑（§6.6）   |
| `VAULT_LEVEL_INCOMPATIBLE`     | `409, false, AskUser` | 有电脑不支持 `vault1`（§5.5 同步等级）                                             |
| `VERSION_CONFLICT`             | 现有                  | 用户路由带的 `version` 已过期（§8.3）                                              |

### 7.3 状态（设置页与托盘；`GET /api/v1/vault/status`，User）

| 状态                            | 含义                                                                                                               |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `VAULT_OK`                      | 正常                                                                                                               |
| `VAULT_OFF`                     | 未打开密钥库同步（本机部分照常）                                                                                   |
| `VAULT_UNAVAILABLE`             | DPAPI 不可用或 keyring 解不开；界面提供「用恢复码打开」                                                            |
| `VAULT_JOIN_PENDING`            | 正在等别的电脑批准                                                                                                 |
| `VAULT_REKEYING`                | 撤销换空间中（等待新空间的密钥库建好或本机重建）                                                                   |
| `VAULT_RECOVERY_INPUT_NEEDED`   | `rauth_pending = 1`，列出此期间轮换过 LK 或新加入的电脑                                                            |
| `VAULT_GUARD_PARTIAL`           | 写入防线只覆盖了部分条目（N / M）                                                                                  |
| `VAULT_GUARD_OFF`               | 密钥库不可用，写入防线未生效                                                                                       |
| `VAULT_HISTORY_PINNED_OVER`     | 换钥期间被引用的历史超过 `HISTORY_BYTES_MAX`                                                                       |
| `VAULT_TOMBS_OVER`              | 墓碑超过软上限且没有可清的                                                                                         |
| `VAULT_RUN_DIRS_LEFT`           | 有删不掉的运行临时目录（列出路径）                                                                                 |
| `VAULT_STALE_RECOVERY_CODE`     | 有电脑在用已更换的恢复码（在旧纪元写入，被丢弃）                                                                   |
| `VAULT_INTEGRITY`               | 收到同 `vrev` 不同正文、在用纪元的文档认证失败等完整性异常（诊断；损坏的指针列出条目名，可「用本机版本修复云端」） |
| `VAULT_UPGRADE_NEEDED`          | 读到不兼容的密钥库文档（§4.5.1），列出受影响的条目数                                                               |
| `VAULT_EPOCH_PENDING`           | 清单已到新纪元，还没拿到给本机的封装（§6.6）                                                                       |
| `VAULT_RECOVERY_CHANGE_PENDING` | 清单上有换纪元占位；占位满 `CHANGE_CLAIM_TTL` 后提供「取消」（不会自动取消）                                       |
| `VAULT_LK_ROTATE_PENDING`       | 采用新纪元后本机的 LK 轮换还没做完（§6.6「待轮换 LK」）；做完之前本机不算换码完成                                  |
| `VAULT_RECOVERY_UNVERIFIED`     | 清单有恢复码，但这台电脑还没核对过恢复封装可用（§6.6「核对恢复码」）；只表示「未核对」，不表示有错                 |
| `VAULT_REOPEN_PENDING`          | 重新打开同步时云端状态不能确定（§5.5），停用引用与钥匙都保留，等待重试或用户选择重置                               |

## 8. 接口

### 8.1 MCP `atm_secret`（profile `secrets`）

| 参数                                       | 类型与上限                                                                                                                  |
| ------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------- |
| `op`                                       | `list` / `run` / `status` / `cancel` / `request`；省略时：只有 `command` → `run`，只有 `run_id` → `status`，都没有 → `list` |
| `project`                                  | ≤ 20（同 core）                                                                                                             |
| `session`                                  | ≤ 128（同 core）                                                                                                            |
| `command`                                  | `GRANT_NAME`                                                                                                                |
| `args`                                     | 字符串数组，≤ `EXTRA_ARGS_MAX` 项，每项 ≤ 4,096 字节                                                                        |
| `run_id`                                   | ULID                                                                                                                        |
| `since`                                    | 非负整数（§6.7 输出偏移）                                                                                                   |
| `wait_seconds`                             | 0～`WAIT_MAX`，默认 `WAIT_MAX`                                                                                              |
| `name`、`argv`、`cwd`、`secrets`、`reason` | `request` 用；上限同 §1 与 `vault_requests`                                                                                 |

返回（`structuredContent` 与文本同一份 JSON）：

- `list`：`{commands: [{name, status, items: [条目名]}]}`，`status` 取 §5.2 表的值或 `AVAILABLE`、`CONFIRM_EACH`。
- `run` / `status`：`{state, runId, exitCode?, output, from, next, dropped, truncated}`；`state` 是 §5.4 的状态小写。
- `request`：`{state: "pending_user", requestId}`。
- 输出 schema 在 `OUTPUT_BUDGET`（`native/http/src/output.rs:16`，3,072 字节）之内，入参 schema 在 `PROFILE_BUDGET`（`native/http/src/tools.rs:1013`）之内，WI-05 实测并写进生成文档。

### 8.2 begin 回执提示

`atm_begin` 回执顶层身份字段 `secret_commands`：`{"names": [...], "more": bool, "via": "atm_secret" | "atm secret run <名字>"}`。条件、裁剪与游标合同见 ADR-020 §7.2；`names` 是 `list` 里 `AVAILABLE` 与 `CONFIRM_EACH` 的命令名，按名字排序，取前 `HINT_NAMES_MAX` 个。

### 8.3 REST

| 路由                                                            | 能力                  | 主体                                                                                                                                      |
| --------------------------------------------------------------- | --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /api/v1/projects/:code/secret-commands`                    | `vault.commands_read` | Agent、User                                                                                                                               |
| `POST /api/v1/projects/:code/secret-runs`                       | `vault.run`           | Agent、User                                                                                                                               |
| `GET /api/v1/projects/:code/secret-runs/:id?session&since&wait` | `vault.run`           | Agent、User（Agent：运行的 `agent_id` 是调用方，且 `session_id` 等于参数 `session`；会话已关闭也可以查；不满足 → `SECRET_RUN_NOT_FOUND`） |
| `POST /api/v1/projects/:code/secret-runs/:id/cancel`            | `vault.run`           | 同上                                                                                                                                      |
| `POST /api/v1/projects/:code/secret-requests`                   | `vault.request`       | Agent                                                                                                                                     |
| `/api/v1/vault/*`（下表）                                       | 见下表                | 只经 ui-bridge 的 User；Agent HTTP 上是不读 body 的拒绝桩（`native/http/src/rest.rs:1127` 的写法）                                        |

**用户路由**（前缀 `/api/v1/vault`；请求与响应都是 JSON；带 `version` 的请求在 §6.1 第 1 步比较，不等 → 现有的 `VERSION_CONFLICT`，`domain/src/error.rs:155`；值只出现在标「值」的请求或响应里，不进日志与回执）：

| 方法与路径                                            | 能力                   | 请求                                                                                                         | 响应                                                                                                                         |
| ----------------------------------------------------- | ---------------------- | ------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------- |
| `GET /status`                                         | `vault.read`           | —                                                                                                            | §7.3 的状态数组与计数                                                                                                        |
| `GET /items`                                          | `vault.read`           | —                                                                                                            | `[{id, name, kind, size, binary, state, version, updatedAt, lastUsedAt}]`（`state` 是 §5.1 的状态名；`TOMB` 只计数，不列）   |
| `POST /items`                                         | `vault.write`          | `{name, kind, value(值), note, sync}`                                                                        | `{id, version}`                                                                                                              |
| `PATCH /items/:id`                                    | `vault.write`          | `{version, name?, value?(值), note?}`                                                                        | `{version}`                                                                                                                  |
| `DELETE /items/:id?version`                           | `vault.write`          | —                                                                                                            | `{}`                                                                                                                         |
| `POST /items/:id/sync`                                | `vault.write`          | `{version, op: "on" \| "off" \| "resync"}`                                                                   | `{version, state}`                                                                                                           |
| `GET /items/:id/history`                              | `vault.read`           | —                                                                                                            | `[{historyId, reason, vrev?, sourceSite?, createdAt}]`                                                                       |
| `GET /history?deleted=1`                              | `vault.read`           | —                                                                                                            | 有历史、但当前没有 `vault_items` 行的条目：`[{itemId, name, kind, lastReason, lastAt, tomb}]`（`tomb` = 有 `vault_sync` 行） |
| `POST /items/:id/history/:hid/restore`                | `vault.write`          | `{version}`（当前有行）或 `{absent: true}`（当前没有行，§6.1 第 1 步要求仍然没有）                           | `{id, version}`：一次新的本机写入，结果见下表                                                                                |
| `POST /items/:id/reveal`                              | `vault.reveal`         | —                                                                                                            | `{value(值), revealSeconds}`（§6.12 先记录后使用）                                                                           |
| `POST /items/:id/copy`                                | `vault.reveal`         | —                                                                                                            | `{clearAfterSeconds}`                                                                                                        |
| `POST /items/:id/save-file`、`POST /items/export-env` | `vault.reveal`         | `{ids}`（目标由宿主弹系统对话框）                                                                            | `{written, skipped: [条目名]}`                                                                                               |
| `POST /items/import-env/preview`                      | `vault.write`          | —（源文件由宿主弹对话框）                                                                                    | `{token, entries: [{name, bytes, exists}]}`                                                                                  |
| `POST /items/import-env/commit`                       | `vault.write`          | `{token, names}`                                                                                             | `{created, updated}`                                                                                                         |
| `POST /items/:id/repair`                              | `vault.sync_configure` | `{revision}`（§6.3 损坏时看到的修订号）                                                                      | `{}`                                                                                                                         |
| `GET /grants?project`、`GET /requests?project&state`  | `vault.read`           | —                                                                                                            | 授权（全部 §6.10 字段、`status`、`version`）；申请                                                                           |
| `POST /grants`                                        | `vault.grant`          | §6.10 的字段                                                                                                 | `{id, version, defDigest}`（同时批准）                                                                                       |
| `PATCH /grants/:id`                                   | `vault.grant`          | `{version, …字段}`                                                                                           | `{version, defDigest}`（同时批准）                                                                                           |
| `POST /grants/:id/revoke`                             | `vault.grant`          | `{version}`                                                                                                  | `{}`                                                                                                                         |
| `POST /requests/:id/approve`                          | `vault.grant`          | `{edits?}`（用户改过的字段）                                                                                 | `{grantId}`                                                                                                                  |
| `POST /requests/:id/reject`                           | `vault.grant`          | —                                                                                                            | `{}`                                                                                                                         |
| `POST /runs/:id/confirm`                              | `vault.grant`          | `{decision: "run" \| "deny", grantVersion}`                                                                  | `{state}`（§6.7，授权版本变了 → `DENIED`）                                                                                   |
| `GET /audit?cursor`                                   | `vault.read`           | —                                                                                                            | `{entries, next}`                                                                                                            |
| `POST /sync/enable`、`POST /sync/disable`             | `vault.sync_configure` | —                                                                                                            | `{state}`                                                                                                                    |
| `GET /sync/joins`                                     | `vault.sync_configure` | —                                                                                                            | `[{jid, vdid, name, at}]`                                                                                                    |
| `GET /sync/joins/:jid/sas`                            | `vault.sync_configure` | —                                                                                                            | `{sas, pk}`                                                                                                                  |
| `POST /sync/joins/:jid/approve`                       | `vault.sync_configure` | `{pk}`（显示核对码时的公钥）                                                                                 | `{}`（§6.4 重读不同 → `VAULT_JOIN_CHANGED`）                                                                                 |
| `POST /sync/join/confirm`、`POST /sync/join/cancel`   | `vault.sync_configure` | `{sas}`（本机显示的）                                                                                        | `{state}`                                                                                                                    |
| `POST /recovery/create`、`POST /recovery/change`      | `vault.sync_configure` | 第一次：— → `{code(值), confirmToken}`；第二次：`{confirmToken, lastGroup}`                                  | `{rv}`                                                                                                                       |
| `POST /recovery/input`、`POST /recovery/join`         | `vault.sync_configure` | `{code(值)}`                                                                                                 | `{state}`                                                                                                                    |
| `POST /recovery/cancel-claim`                         | `vault.sync_configure` | `{cid}`                                                                                                      | `{}`                                                                                                                         |
| `POST /recovery/verify`                               | `vault.sync_configure` | `{code(值)}`                                                                                                 | `{result: "checked" \| "missing" \| "wrong_key" \| "damaged", observed: {space, e, rv, revision}}`（§6.6「核对恢复码」）     |
| `POST /recovery/repair`                               | `vault.sync_configure` | `{code(值), space, e, rv, revision}`（取自 verify 的 `observed`，用户点「用本机重写」后才调用）              | `{result: "checked"}`；前置条件变了 → `VAULT_RECOVERY_STATE_CHANGED`                                                         |
| `POST /sync/reset`                                    | `vault.sync_configure` | `{scope: "reopen" \| "join" \| "recovery_op" \| "rekey", cid?}`（`recovery_op` 带 `vault_epoch_change.cid`） | `{state}`（§6.0.6；与当前状态不符 → `VERSION_CONFLICT`）                                                                     |
| `POST /recovery/open-backup`                          | `vault.sync_configure` | `{code(值)}`                                                                                                 | `{state}`                                                                                                                    |
| `POST /lk/rotate`                                     | `vault.write`          | —                                                                                                            | `{lkVer}`                                                                                                                    |

**历史恢复的结果**（满足 §3.1 的 I1～I5；不删高水位，也不在同一个 `vrev` 下改墓碑状态）：

| 当前 `vault_items` | `vault_sync`          | 密钥库同步    | 结果                                                                                                                      |
| ------------------ | --------------------- | ------------- | ------------------------------------------------------------------------------------------------------------------------- |
| 有                 | —                     | —             | 照 §5.1「改」：同一 ID 换值（`SYNCED` 时有新 `vrev` 并上传）                                                              |
| 无                 | 无                    | —             | 同一 ID 新建 `LOCAL`                                                                                                      |
| 无                 | `deleted`（墓碑）     | `ACTIVE`      | 同一 ID 新建 `SYNCED`：新 `vrev`、`active` 指针上传（新版本大于墓碑，`vault_sync` 随之变 `active`，I3 不再适用）          |
| 无                 | `deleted`（墓碑）     | 不是 `ACTIVE` | **新 ID** 新建 `LOCAL`（复制名字、类型、值与备注）；原 ID 的墓碑不动。响应里的 `id` 是新 ID，界面提示「已恢复为本机条目」 |
| 无                 | `detached`            | 任意          | 同一 ID 新建 `DETACHED`，`vrev = NULL`（I4 允许：脱离标记加本机私有副本）                                                 |
| 无                 | `active`（I5 留下的） | `ACTIVE`      | 同一 ID 新建 `SYNCED`：新 `vrev` 并上传                                                                                   |
| 无                 | `active`（I5 留下的） | 不是 `ACTIVE` | 同一 ID 新建 `DETACHED`，`vrev = NULL`（I5）                                                                              |

能力目录的新条目与「用户专属读能力」的枚举修正见 ADR-020 §7.4、WI-02。

### 8.4 CLI（`atm.exe`）

| 退出码 | 含义                                                                                               |
| ------ | -------------------------------------------------------------------------------------------------- |
| 0      | 子进程退出码 0（`run`），或命令成功                                                                |
| 1～5   | 照现有（`native/cli/src/main.rs:12-13`；5 是离线恢复准入冲突）                                     |
| 6      | 子进程非零退出；实际退出码在 stderr 最后一行 `child exit code: <n>` 与 `--json` 的 `childExitCode` |
| 7      | 运行超时                                                                                           |
| 8      | 运行被取消                                                                                         |

- `atm secret run` 没给 `--session` 时开一个新会话；运行创建后先在 stderr 打印一行 `run <运行 ID> session <会话 ID>`（`--json` 是 `runId`、`session` 两个字段），运行到终态后关闭这个会话。流式输出按 `next` 增量读，`dropped > 0` 时打印 `[已丢弃 N 字节输出]`。
- 重新连接：`atm secret status <运行 ID> --session <会话 ID>`、`atm secret cancel <运行 ID> --session <会话 ID>`，走 §8.3 的 Agent 规则（同一个 Agent、同一个会话；会话已关闭也可以）。
- Ctrl+C 发取消并等结果；取消结果未知时打印运行 ID、会话 ID 与「取消结果未知，请用 `atm secret status <运行 ID> --session <会话 ID>` 查看」，退出码 1；连接断开不取消运行。

## 9. 向量

### 9.0 验证方式

机器可读的输入与期望值在仓库里：[`docs/vectors/vault/vectors.json`](./vectors/vault/vectors.json)（`inputs` 与 `expected` 两部分，字段名与本节表格一一对应），独立验证入口是 [`docs/vectors/vault/verify.mjs`](./vectors/vault/verify.mjs)：

```text
node docs/vectors/vault/verify.mjs            # 从 inputs 重算 48 个期望值并比对，另跑 4 项附加检查（3 项拒绝/不匹配、1 项 vrev 排序）；全部通过退出 0
node docs/vectors/vault/verify.mjs <别的.json> # 用于验红：改动任一期望值必须退出 1
```

- 脚本只用 Node 24 自带的 `crypto`（HKDF、HMAC、SHA-256、AES-256-GCM、X25519），与 Rust 实现无关；把任一期望值改掉一位，脚本退出 1（本轮实际验过）。
- 另一套独立实现：Python 3 + `cryptography` 46.0.7 按本节公式从同一份 `inputs` 重算了派生钥、AAD、全部密文、封装、MAC 与授权摘要共 43 项（r2），以及 r3 新增的两个指纹，与 `expected` 一致；核对码、恢复码与编码片段（§9.9，Python `base64`、`urllib.parse`）在 r1 已用 Python 重算一致，之后输入未变。以上 Python 结果是作者的核对记录，仓库里可复核的是 `verify.mjs`。Python 脚本不进仓库，WI-01 起各 WI 的 Rust 测试读同一份 JSON。
- **现在已完成**的是 §9.2～§9.9 的全部期望值（r3 新增两个指纹）与 4 项附加检查；§9.10 的状态机用例是**后续 WI 的验收要求**，期望写在表里，由各 WI 写成 Rust 测试，不在这份 JSON 里。

与同步规格的交叉核对：用同步规格 §10.3 的测试空间密钥算出的 `names` 是 `17c5d7bf…f82f57df`，与同步规格 §10.3 的值相同。

### 9.1 输入

| 名                                | 值                                                           |
| --------------------------------- | ------------------------------------------------------------ |
| 空间密钥                          | `00 01 … 1f`（同步规格 §10.3）                               |
| `spaceId`                         | `0123456789abcdef01234567`（同步规格 §10.4）                 |
| VK_0                              | `20 21 … 3f`                                                 |
| LK（`lk_ver = 1`）                | `40 41 … 5f`                                                 |
| 电脑 A 身份私钥 / 电脑 B 身份私钥 | `60 61 … 7f` / `80 81 … 9f`                                  |
| 临时私钥                          | `a0 a1 … bf`                                                 |
| R                                 | `c0 c1 … df`                                                 |
| nonce（只用于向量）               | `000102030405060708090a0b`                                   |
| 条目 ID                           | `01JFZ8M2Q4G7R5T6Y8V9W0X1V1`                                 |
| `vrev`                            | `0194a3b2c1d00001.00000001.000102030405060708090a0b0c0d0e0f` |
| `jid`                             | `00112233445566778899aabbccddeeff`                           |
| 值                                | `tok_test_0123456789`（UTF-8）                               |

### 9.2 派生钥与名字

| 项                                                             | 值                                                                                                             |
| -------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `names`                                                        | `17c5d7bf8a3518b41e04aa3b79e4f05ec097fd0e61065296305ae25ef82f57df`                                             |
| `V`（条目 ID 上）                                              | `e8dcb59974ff21696a13`                                                                                         |
| 同步子钥 salt `lp("atm-vault-sync/v1", spaceId, 0)`（54 字节） | `0000001161746d2d7661756c742d73796e632f7631000000183031323334353637383961626364656630313233343536370000000130` |
| `K_item`                                                       | `820c3b1f9aadb0985656e98b93f6ef38495e073fc2da579936e53967c51a8d0c`                                             |
| `K_ptr`                                                        | `f0261e047662de1a24afc0d3131c3b29ca687653322798ad8b99af427d0b4f22`                                             |
| `K_meta`                                                       | `73e1434745460651bce20d37fef073a6c5631f49c83118b5c36b0809fab39210`                                             |
| `K_local`                                                      | `a04c225739c07da0bdd75c1a680702aeb41a9333e24b64b0053a6a8b023d112a`                                             |
| 指纹 `fp(VK_0)`（§3.2）                                        | `538cadaf9f3672039115cc0ef9614717`                                                                             |
| 指纹 `fp(K_rauth(0123456789abcdef01234567))`                   | `32a8b8973380cf4b6956ac5c115d8463`                                                                             |

### 9.3 AAD（`lp` 编码，hex）

| 用途                            | 字节数 | hex                                                                                                                                                                                                                                                                                          |
| ------------------------------- | ------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 指针                            | 76     | `0000000b7661756c742d7074722f3100000018303132333435363738396162636465663031323334353637000000013000000018762f692f6538646362353939373466663231363936613133`                                                                                                                                   |
| 清单                            | 56     | `0000000c7661756c742d6d6574612f3100000018303132333435363738396162636465663031323334353637000000013000000003762f6d`                                                                                                                                                                           |
| 正文                            | 141    | `0000000c7661756c742d6974656d2f310000001830313233343536373839616263646566303132333435363700000001300000001a30314a465a384d325134473752355436593856395730583156310000003a303139346133623263316430303030312e30303030303030312e3030303130323033303430353036303730383039306130623063306430653066` |
| 本机条目（`lk_ver = 1`，`env`） | 64     | `000000127661756c742d6c6f63616c2d6974656d2f310000001a30314a465a384d32513447375235543659385639573058315631000000013100000003656e76`                                                                                                                                                           |

### 9.4 本机条目密文

- 明文：`{"note":"","v":1,"value":"dG9rX3Rlc3RfMDEyMzQ1Njc4OQ"}`
- `cipher`（`ciphertext ‖ tag`）：`5ed0955399e67c559b7be7512611aa7c3aed0c0e7f953ad82ce74ea385d11f6223e12fecd37c498d5ca7358c11d7e7801ee17b7289c453a06acdf67aba00a7e4b8fb1c0f9e2f`

### 9.5 正文、指针、墓碑

| 项                               | 值                                                                                                                                                                                                                                                                                                                                                                                                                             |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 正文明文                         | `{"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","kind":"env","name":"DEPLOY_TOKEN","note":"","v":1,"value":"dG9rX3Rlc3RfMDEyMzQ1Njc4OQ"}`                                                                                                                                                                                                                                                                                                  |
| 正文 `ciphertext ‖ tag`          | `e14a5d993d9084d4fb68167f2aeefcae8eff8ad336500d3ed104752be2f24fa9a51b5fea11462f8515169b7e36833cbe864ce9c73741143c29bcd4c40bea0c5452d7f865a6a6b24547822e0655d8e1a2aba449c4470a6bfa1bce2940144f17055912f4aadcabefe3c38f80359640880db658da962d0a0ddd0f3364a4602a1e343cb1e260ccd2f661766480`                                                                                                                                       |
| 正文地址 SHA-256(nonce ‖ 上一行) | `d07cdcfd4d681b430980b67affec5127257e7d173ec57d111048ef2dd993c8ed`                                                                                                                                                                                                                                                                                                                                                             |
| 指针明文                         | `{"b":"d07cdcfd4d681b430980b67affec5127257e7d173ec57d111048ef2dd993c8ed","id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","r":"0194a3b2c1d00001.00000001.000102030405060708090a0b0c0d0e0f","s":"active","v":1}`                                                                                                                                                                                                                               |
| 指针 `ciphertext ‖ tag`          | `4770df0c92ed420c83c8e719e54fee82ccd18621a3305b1fcf9c2dd6ed85a2678c50d457e5bd7feb37807b6b453546f243ca4dab0f0394b1da890c91b8332c7924cfb45a8e75be9cbd4ae2f03b2619e90216abeb81458b94b8e7afe052035e2c7aab9f9bd0a4fc8e39d81e3a7e08cd7d5ecd3cd94740afeea7df6a90ba1153db789080dce895da5f13df690d1a440990a5cc08851bdafd567376296300de74505d306d3a36973fc6e5e9aa36dc36fb5d414294e369ce6c18bea317f5811b0d979fe96a5fc6bf5fd912cd5baffa6c` |
| 墓碑明文（`hlc` +1）             | `{"b":null,"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","r":"0194a3b2c1d00002.00000001.000102030405060708090a0b0c0d0e0f","s":"deleted","v":1}`                                                                                                                                                                                                                                                                                            |
| 墓碑 `ciphertext ‖ tag`          | `4770df0c92a15350d887a113e709e0c4cad8fd05cd3b2614a69808d788d19037b00bb75f80ba15ef56d46e23567057ad02cf4bf60a5396e3dcd25893ba6778702fd2e752db21ac80af12a8e2313418e87a60c2e3f847ef90c9e0cae53e053e244da2aa9beba5ce8f7ec45a6a70109c6f55d66cdd1847e9e8f2997682fc0358c435d06759dfc77d79128adb9b7616aa2da2`                                                                                                                           |

### 9.6 身份、核对码、成员封装

| 项                                    | 值                                                                                                                                                                                                                                                                 |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| A 公钥                                | `675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f`                                                                                                                                                                                                 |
| B 公钥                                | `493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d`                                                                                                                                                                                                 |
| A 的 `vdid` / B 的 `vdid`             | `vd16786d4e5ef744112f1a` / `vd51600d1bad28ef936e05`                                                                                                                                                                                                                |
| 核对码（B 申请、A 批准，`level = 1`） | `3ZY6Q-GEKJM-10XED-3H62E-FGDA6R`                                                                                                                                                                                                                                   |
| X25519(A, B)                          | `fbfb11adeb1d6f71c0571bc1b5dd87519f9a6620b10a5ebc314cbd420c43ba43`                                                                                                                                                                                                 |
| 成员封装 AAD（A → B，128 字节）       | `000000137661756c742d777261702d6d656d6265722f3100000018303132333435363738396162636465663031323334353637000000013000000020675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f00000020493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d` |
| `K_wrap`                              | `03b4bc59da8223e86bfb0598bad9c041e557bf551856c6a24a912e440cfab722`                                                                                                                                                                                                 |
| 封装 VK_0 的 `ciphertext ‖ tag`       | `20b9a62793bb3dcbb22d5631b0ef656932cc0af52e5b41e29a5eae1dbcaebd08b8f614a675511f871f6d7eb1a9ae1062`                                                                                                                                                                 |

### 9.7 恢复

| 项                                                          | 值                                                                                                                                                                                                                                                                                                                                         |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 恢复码                                                      | `atmv1:R30W5-GY4RQ-3CFJ6-9SB5W-SKEES-Z8D3M-PKTKA-XDNYR-V7DDQ-Q6XVV-FKY60`                                                                                                                                                                                                                                                                  |
| `rsk`                                                       | `8916831ca6151615a66df55d4ce1c7c23cf425ed3e47506915fe92bc4b9ce325`                                                                                                                                                                                                                                                                         |
| `rpk`                                                       | `f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b`                                                                                                                                                                                                                                                                         |
| `K_rauth(0123456789abcdef01234567)`                         | `3c68ac8c7966befb4adc32855c67867ba00556c582958263e66f0d85651ef23e`                                                                                                                                                                                                                                                                         |
| `K_rauth(fedcba9876543210fedcba98)`（另一个空间，互不相同） | `b239fed68a12301998d1403f9cdc4cd88129c5bb77ded526c0626cb32a6c9a3c`                                                                                                                                                                                                                                                                         |
| 临时公钥                                                    | `605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c`                                                                                                                                                                                                                                                                         |
| X25519(临时, rpk) = X25519(rsk, 临时公钥)                   | `69724705e22214206d0ca5d90bf93cdfb3174a369af6af1dc164a83be271894d`                                                                                                                                                                                                                                                                         |
| VK 恢复封装 AAD（`e = 0`、`rv = 1`，138 字节）              | `000000187661756c742d777261702d7265636f766572792d766b2f31000000183031323334353637383961626364656630313233343536370000000130000000013100000020605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c00000020f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b`                                                     |
| VK 恢复封装 `ciphertext ‖ tag`                              | `39908c67854e2baaa6986f9fa0e10415b3416203ace3b29599106aac330759c707456cf58e0f7a0be416622ba44c6cb0`                                                                                                                                                                                                                                         |
| VK 恢复封装 `mac`                                           | `a81521b1fe5438712fdf0d8c88fd08ac0969011d526e5ce55f831e673284d767`                                                                                                                                                                                                                                                                         |
| LK 恢复封装 AAD（A、`lk_ver = 1`、`rv = 1`，164 字节）      | `000000187661756c742d777261702d7265636f766572792d6c6b2f310000001830313233343536373839616263646566303132333435363700000016766431363738366434653565663734343131326631610000000131000000013100000020605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c00000020f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b` |
| LK 恢复封装 `ciphertext ‖ tag`                              | `ade2b25b337d4f480ac3305eb25905d4451e17bd527eda890279396d38d70f35c75257204373b942b67c45d36afa2a61`                                                                                                                                                                                                                                         |
| LK 恢复封装 `mac`                                           | `124d018aad046f43e61bd5d1fcb03b5202c98300ebb8e9535da35ae4924a1afa`                                                                                                                                                                                                                                                                         |
| 互换：把 VK 恢复封装的密文按 LK 恢复封装的 AAD 与钥匙解     | 认证失败（拒绝）                                                                                                                                                                                                                                                                                                                           |

WI-11 另加两条拒绝向量（由实现按上面的输入生成、断言失败）：LK 恢复封装换成另一台电脑的 `vdid`；`mac` 用 `K_rauth(fedcba…)` 验。

### 9.8 授权摘要

- `D` 的 JCS：`{"allow_extra_args":0,"argv":["deploy","--prod"],"bindings":[{"as":"env","env":"DEPLOY_TOKEN","item":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1"}],"confirm":0,"cwd":".","env":{"NODE_ENV":"production"},"expires_at":null,"interpreter":"C:\\Windows\\System32\\cmd.exe","name":"deploy","program":"C:\\Tools\\deploy.cmd","project":"01JFZ8M2Q4G7R5T6Y8V9W0X1Z0","session":null,"timeout_s":600,"v":1}`（JSON 文本，`\\` 是转义后的一个反斜杠）
- `def_digest`：`057e263234c4605bd1f2c0ad80d06d4a2d7086eee53d67a16e2d84c3eca81b9b`
- r1 的值 `3ebb51d5…` 是不含 `name` 的错误版本，作废（R1-P1-07）。

### 9.9 编码片段

值 `sk-t€st/+?é`（UTF-8 14 字节）的 `enc(v)` 加原文，按生成顺序：

| 片段                             | 来源                               |
| -------------------------------- | ---------------------------------- |
| `sk-t€st/+?é`                    | 原文                               |
| `c2stdOKCrHN0Lys/w6`             | a = 0，标准                        |
| `c2stdOKCrHN0Lys_w6`             | a = 0，URL 安全                    |
| `NrLXTigqxzdC8rP8Op`             | a = 1（标准与 URL 安全相同，去重） |
| `zay104oKsc3QvKz/Dq`             | a = 2，标准                        |
| `zay104oKsc3QvKz_Dq`             | a = 2，URL 安全                    |
| `736b2d74e282ac73742f2b3fc3a9`   | hex 小写                           |
| `736B2D74E282AC73742F2B3FC3A9`   | hex 大写                           |
| `sk-t%E2%82%ACst%2F%2B%3F%C3%A9` | 百分号编码                         |

### 9.10 手算

| 项             | 输入                                                                                                     | 期望                                                                                                                                     |
| -------------- | -------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `vrev` 排序    | `…0001.0000000a.<wid>` 与 `…0001.00000002.<wid>`（hlc 相同）                                             | 前者较大（site 10 > 2）                                                                                                                  |
| `vrev` 排序    | hlc 与 site 相同，`wid` `00…01` 与 `00…02`                                                               | 后者较大                                                                                                                                 |
| `lp`           | `lp("", "0")`                                                                                            | `00000000` `0000000130`                                                                                                                  |
| 核对码分组     | 26 个字符                                                                                                | `5-5-5-5-6`                                                                                                                              |
| 恢复码长度     | 34 字节                                                                                                  | 55 个字符，11 组                                                                                                                         |
| 指针合法性     | `s = active, b = null`                                                                                   | 丢弃                                                                                                                                     |
| 指针合法性     | `s = deleted, b ≠ null`                                                                                  | 丢弃                                                                                                                                     |
| 接收           | 本机 `vrev = r`，收到相同 `r`、在用纪元（换纪元后的重写）、正文相同                                      | 不改状态                                                                                                                                 |
| 接收           | 本机 `vrev = r`，收到相同 `r`、正文不同                                                                  | 保留本机，`VAULT_INTEGRITY`                                                                                                              |
| 重建           | base `active v10`，own `deleted v20`（本机已接受过这条墓碑）                                             | 新空间 `deleted v20`（R4-P2-01）                                                                                                         |
| 重建           | base `v10`，own `v20`（已被他人 `v30` 覆盖，历史可得），本机当前 `v30`                                   | 新空间 `v20`，本机 `v30` 进历史 `REKEY`                                                                                                  |
| 重建           | base 没有，本机有他人写的 `v15`，own 没有                                                                | 本机这一行进历史 `REKEY` 并删除                                                                                                          |
| 首次收到       | 本机没有这个条目，收到 `deleted v5`                                                                      | 只建 `vault_sync (v5, deleted)`，没有 `vault_items` 行                                                                                   |
| 首次收到       | 本机没有这个条目，收到 `detached v5`                                                                     | 只建 `vault_sync (v5, detached)`                                                                                                         |
| 首次收到之后   | 上一行之后再收到 `active v4`（回放）                                                                     | 丢弃                                                                                                                                     |
| 脱离           | `DETACHED` 改过，收到 `active v9`                                                                        | 本机值进历史 `DETACHED_LOCAL`，换成 v9，`SYNCED`                                                                                         |
| 冻结           | `vault_sync (v7, active)`，`vault_items` 与历史里都没有 v7 的正文                                        | 不进 BV                                                                                                                                  |
| 冻结与建新空间 | `vault_sync (v8, deleted)`                                                                               | BV 有它，新空间只写指针，不解密任何东西                                                                                                  |
| 上传           | 云端指针是较新纪元                                                                                       | 不写，触发采用新纪元                                                                                                                     |
| 上传           | 云端指针是旧纪元                                                                                         | 以读到的修订号覆盖，`vrev` 不变                                                                                                          |
| 上传           | 云端指针在用纪元、认证失败                                                                               | 不写，`VAULT_INTEGRITY`，等用户修复                                                                                                      |
| 换纪元         | 两台同时更换，都选 `t = ehi + 1`                                                                         | 只有一台占位成功；失败的一台从未上传封装                                                                                                 |
| 换纪元         | 占位后崩溃，用户在 `CHANGE_CLAIM_TTL` 后取消，发起方醒来                                                 | 发起方在下一步发现 `next.cid` 不是自己，放弃                                                                                             |
| LK             | 轮换事务回滚，keyring 已有 `ver = 2`、`lk_active = 1`                                                    | 继续用 1；下一次轮换生成 3                                                                                                               |
| 墓碑清理       | 任务 `(v5, deleted)`，云端已是 `active v9`                                                               | 不删云端，本机行不动                                                                                                                     |
| 墓碑清理       | 任务 `(v5, deleted)`，云端相同，DELETE 返回 409                                                          | 停止，不追最新修订号                                                                                                                     |
| 项目永久删除   | 有 `RUNNING` 的运行                                                                                      | 拒绝                                                                                                                                     |
| 项目永久删除   | 有 `REMOVE_FAILED` 的运行                                                                                | 删除项目，运行行保留到目录删掉                                                                                                           |
| 授权摘要       | 只改授权名                                                                                               | `def_digest` 变，`NEEDS_APPROVAL`                                                                                                        |
| 换纪元         | 第 4 步切换 CAS 成功、响应丢失（或成功后记 `SWITCHED` 之前崩溃），本机仍是 `WRAPPED`                     | 判定为「本次已提交」，转采用；钥匙与封装都不删                                                                                           |
| 换纪元         | 发起方离线期间占位被取消，又有人完成了 `t + 1`                                                           | 判定为「之后又换过纪元」：只删本次准备的钥匙，走普通采用                                                                                 |
| 首次生成       | 清单 CAS 成功后崩溃，`step = PREPARED`、`v/r/<e>.1` 没传                                                 | 判定为「本次已提交」，记 `META_DONE`，补传恢复封装；在用 VK 不动                                                                         |
| 首次生成       | 发起方永远不回来，清单 `rv = 1` 而 `v/r/<e>.1` 不存在                                                    | 满 1 小时后任一成员补写恢复封装                                                                                                          |
| 首次生成       | 另一台先生成了                                                                                           | 放弃：只删本次登记的 `K_rauth`，在用 VK 仍在 keyring                                                                                     |
| 采用新纪元     | 采用事务提交后、LK 轮换前崩溃                                                                            | 启动时 `lk_rotate_rv` 非空，补做轮换；之前设置页显示 `VAULT_LK_ROTATE_PENDING`                                                           |
| 打开备份       | 用恢复码打开备份 → 退出 → 重新打开                                                                       | `sstate = OFF`，keyring 只有那一版 LK，启动检查通过，本机值可用；之后能重新加入                                                          |
| 版本号         | 打开编辑框后收到远端更新，再提交旧 `version`                                                             | `VERSION_CONFLICT`                                                                                                                       |
| 版本号         | 条目删除后被远端恢复，拿删除前的 `version` 请求                                                          | `VERSION_CONFLICT`（重建的行取新的 `version_seq`）                                                                                       |
| 自封装         | 发起方读到 `v/w/<t>/<自己>`，`fpk` 等于本机身份公钥                                                      | 接受，解出的钥匙必须等于准备的 VK_t                                                                                                      |
| 恢复封装冲突   | `CREATE` 发起方回来补传 `v/r/<e>.1`，云端已有别的成员补写的一份（字节不同、`mac` 用 `K_rauth` 验证通过） | 本条 `DONE`；不解封装、不声称核对过 VK                                                                                                   |
| 恢复封装冲突   | 同上，但 `mac` 验不过                                                                                    | `VAULT_INTEGRITY`，不覆盖                                                                                                                |
| 换纪元         | 本机 `PREPARED`（占位 CAS 超时），获胜方已用同一个 `t` 切换                                              | 判定为「竞争失败」：经受信封装认证获胜清单，放弃本次，采用获胜方的 `t`                                                                   |
| 换纪元         | 本机 `CLAIMED`，云端 `e = t` 却认证不过登记的 VK_t                                                       | `VAULT_INTEGRITY`，钥匙不删                                                                                                              |
| 撤销换空间     | 发起方发布了新空间 `v/m`、本机切换之前崩溃                                                               | 启动时 `vault_rekey.new_vk_fp` 指向的钥匙在保留集合里不被删；重传发件表里的同一份明文，`v/m` 409 且内容相同 → 切换                       |
| 建锚           | `v/m` 创建成功、本机记 `ACTIVE` 之前崩溃                                                                 | 启动时 `JOINING`、`jid` 为空、`vk_fp` 非空 → 读 `v/m` 用 VK_0 认证通过 → `ACTIVE`                                                        |
| 关闭同步       | 关闭后启动                                                                                               | 停用引用指着的 VK 与 `K_rauth` 仍在 keyring；启动检查只要求 LK                                                                           |
| 关闭同步       | 关闭后重新打开，本机仍在 `members`、纪元没变                                                             | 直接回到 `ACTIVE`，不需要别的成员批准                                                                                                    |
| 历史恢复       | 关闭同步期间恢复一个墓碑条目的历史                                                                       | 新 ID 的 `LOCAL` 条目；原 ID 只剩墓碑（I3 成立）                                                                                         |
| 重新打开同步   | 关闭后重新打开，云端清单损坏（认证不过）                                                                 | 等待：`OFF`、停用引用与钥匙都保留，`VAULT_REOPEN_PENDING`；云端恢复正确后再试可直接回到 `ACTIVE`                                         |
| 重新打开同步   | `CURRENT` 清单里没有本机                                                                                 | 与「同空间清单只增不减成员」矛盾：等待并标 `VAULT_INTEGRITY`，引用与钥匙不动；本机真被撤销时表现为已离开机器空间（本机事实），那时才清理 |
| 撤销换空间     | 发起方新空间 `v/m` 提交后响应丢失；保留方随后批准了新电脑、补输入了恢复码                                | 发起方续做读到已认证、`ver` 更大的清单 → 本次已提交，按最新清单切换（`manifest_ver`、`rauth` 取最新）                                    |
| 撤销换空间     | 同上，但之后还换过纪元                                                                                   | 受信封装的 `fpk` 在 REKEY 的 TRUSTED 里 → 切换后同一事务采用新纪元                                                                       |
| 建锚           | `v/m` 已存在但用 VK_0 认证不过                                                                           | 等待；用户选择「加入已有的密钥库」后才清掉 VK_0 的登记                                                                                   |
| 补输入         | 清单 CAS 成功后崩溃                                                                                      | 判定为本次已提交，从 `META_DONE` 补传恢复封装                                                                                            |
| 用恢复码加入   | 合并清单后崩溃                                                                                           | 启动时 `JOINING`、`join_via = RECOVERY`，续做认证到本机在成员里 → `ACTIVE`                                                               |
| 核对恢复码     | 恢复封装 `mac` 正确但解出的不是在用 VK                                                                   | `verify` 返回 `wrong_key`；用户确认后 `repair` 条件删除再重写，记 `recovery_checked_json`                                                |
| 恢复封装冲突   | 只凭 `mac` 接受了别人补写的封装                                                                          | 设置页仍显示 `VAULT_RECOVERY_UNVERIFIED`，不显示「已核对」                                                                               |
| 重新打开同步   | 关闭后重新打开，云端是一份比停用的 `manifest_ver` 旧、但能认证的清单                                     | `STALE`：等待；不覆盖 `manifest_ver`、恢复字段，不清引用                                                                                 |
| 撤销换空间     | 发起方续做时读到的新纪元清单，封装来自本次被撤销的那台电脑                                               | `Unknown`：等待；不据此认定本次已提交                                                                                                    |
| 撤销换空间     | 保留方准备阶段收到 `v/w/0/<自己>`，`from` 是本次被撤销的电脑                                             | 拒绝这份封装（REKEY 的 REVOKED），继续等                                                                                                 |
| 用恢复码加入   | 合并清单成功、进 `ACTIVE` 之前崩溃；随后别的成员更换了恢复码                                             | 续做经 JOIN 受信依据（第 1 步确认过的成员公钥）认证新纪元清单 → `ACTIVE` 并采用；核对证据随之失效，显示未核对                            |
| SAS 加入       | 第 4 步之后崩溃，随后换过纪元                                                                            | 续做用持久化的批准方公钥认证受信封装 → `ACTIVE` 并采用                                                                                   |
| 核对证据       | 换空间时保留原恢复码（`rv` 不变）                                                                        | 空间与 `vk_fp` 变了，`recovery_checked_json` 失效，显示未核对                                                                            |
| 修复恢复封装   | `verify` 之后、`repair` 之前别人重写了封装                                                               | `repair` 前置条件不符 → `VAULT_RECOVERY_STATE_CHANGED`，重新核对                                                                         |
| 用户重置       | 有 `vault_epoch_change` 行（`CHANGE`，`WRAPPED`），清单长期读不到                                        | `recovery_op` 重置：删本机记录；云端若已切换，之后经本机的自封装采用                                                                     |
| 旧纪元替换     | 采用新纪元后，旧纪元指针按 `observe` 是 `Unknown(NO_KEY)`                                                | 仍按 §6.0.4 第 4 条替换（授权来自本机已采用的纪元与待传版本），CAS 用读到的修订号                                                        |

### 9.11 交付

| 文件                                              | 内容                      | 谁用                                                                                                                                         |
| ------------------------------------------------- | ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `docs/vectors/vault/vectors.json`（WI-00 已交付） | §9.1～§9.9 的输入与期望值 | WI-01（§9.2 本机部分、§9.4）、WI-03（§9.8、§9.9 遮罩）、WI-04（§9.9 防线）、WI-08（§9.2 同步部分、§9.3、§9.6）、WI-09（§9.5）、WI-11（§9.7） |
| `docs/vectors/vault/verify.mjs`（WI-00 已交付）   | 独立验证入口              | CI 可以直接跑；各 WI 改向量时必须先让它通过                                                                                                  |
| §9.10 的用例                                      | 状态机与流程的期望        | 各自的 WI 写成 Rust 测试，验收时逐条对照                                                                                                     |

## 10. 实现落点

| 内容                                                                    | 位置                                                            | WI                                                |
| ----------------------------------------------------------------------- | --------------------------------------------------------------- | ------------------------------------------------- |
| 常量、`lp`、`b32c`、派生、AEAD 包装、文档编解码、`enc(v)`、Aho–Corasick | 新 crate `native/vault`（`atm-vault`）                          | WI-00 的向量；WI-01、WI-03、WI-04、WI-08 各取所需 |
| DPAPI 显式 entropy                                                      | `native/sync/src/dpapi.rs`                                      | WI-01                                             |
| 迁移 `<n>_vault_local.sql`、purge、导出与恢复的守卫                     | `native/store`                                                  | WI-01                                             |
| 迁移 `<m>_vault_sync.sql`                                               | `native/store`                                                  | WI-08                                             |
| 服务（条目、授权、申请、使用记录、清理）                                | `native/service/src/vault/`                                     | WI-01、WI-02                                      |
| 运行器                                                                  | `native/vault/src/runner.rs`（Windows 部分 `cfg(windows)`）     | WI-03                                             |
| 写入防线接入                                                            | `native/service` 各写入口                                       | WI-04                                             |
| MCP、begin 提示、CLI                                                    | `native/http`、`native/service/src/read/brief.rs`、`native/cli` | WI-05                                             |
| 同步：加入、上传、接收、换钥、恢复                                      | `native/sync` 的连接器旁新模块 `vault.rs`                       | WI-08～WI-11                                      |

## 11. ADR 中被本文澄清的地方

| ADR-020 位置                                 | 原文                                                                       | 本文的规则                                                                                                                                                                                                                                                                                                                            |
| -------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| §5.7 重建                                    | 「新空间 = BV + 保留电脑的自有写入」                                       | §6.5：保留方以**新空间里已认证的状态**为基准（BV 加上发起方冻结后、其他保留方已补传的写入），再叠自有写入；这些都只能由持新空间钥匙的成员写出。BV 只决定发起方最初写什么                                                                                                                                                              |
| §2.2 表清单                                  | 9 张表，`vault_items` 有 `sync` 列，`vault_runs` 有 `cleanup_pending` 状态 | §3.1：本机值（`vault_items.mode`）与同步高水位（`vault_sync`）分两张表，关系见不变量 I1～I6；另加 `vault_local`、`vault_outbox`、`vault_rekey`、`vault_rekey_items`、`vault_epoch_change`、`vault_body_gc`、`vault_purge_tasks`；目录清理是独立的 `dir_state` 列；分阶段 A、B 两个迁移                                                |
| §5.4                                         | 没有定义 `vdid`、申请 ID 的格式                                            | §2.4                                                                                                                                                                                                                                                                                                                                  |
| §3.2 批处理                                  | 「程序路径同样不得含这些字符」（含空格与括号）                             | §6.11 照 ADR 原文，**不放宽**。r1 曾提议允许空格与括号（`C:\Program Files\…\pnpm.cmd` 是常见情形），评审认为理由成立，但这改变已批准的合同，**待用户拍板**；拍板放宽时只改 §6.11 这一条与对应的 WI-03 验收                                                                                                                            |
| §5.8 恢复码                                  | 「`atmv1:` + base32 + 校验位」                                             | §4.8：Crockford base32、2 字节校验、5 个一组；生成时输入最后一组确认已抄下                                                                                                                                                                                                                                                            |
| §5.5 接收                                    | 只写了 `vrev` 较大才接受                                                   | §6.2：旧纪元指针丢弃、较新纪元先采用新纪元；相同 `vrev` 不改状态，状态或正文不同按完整性错误；首次收到的墓碑与脱离标记只记高水位（§5.1）                                                                                                                                                                                              |
| §5.4 CAS 409                                 | 「认证通过后重新比较版本号，自己的较大才重写」                             | §6.3：认证不通过的情形分成不兼容、缺钥（较新纪元 / 旧纪元）、损坏；只有旧纪元允许按读到的修订号替换（同 `vrev` 跨纪元），损坏只由用户触发修复，其余都不写                                                                                                                                                                             |
| §5.8 更换恢复码                              | 「同一空间内换新纪元 `VK_{e+1}`」                                          | §6.6：`CHANGE` 的占位 → 发布封装 → 切换清单 → 采用并补发；纪元号取 `ehi + 1`、永不复用；结果不确定时按云端清单「判定」，已提交的一定转采用；首次生成是独立的 `CREATE` 步骤；每台电脑的 LK 轮换由持久标记 `lk_rotate_rv` 保证做完                                                                                                      |
| §5.8 恢复封装                                | 「VK_e 封装给当前恢复公钥」，没说谁写、写重了或写错了怎么办                | §6.6：发起方写，缺了满 1 小时任一成员补写；CAS 冲突时只按字节相同或 `mac` 判定（成员没有恢复私钥）；「已有封装」与「已核对」分开，用户输入恢复码「核对」时才验证并可修复                                                                                                                                                              |
| 保证 6「未认证的同步文档不改变本机任何状态」 | 原则                                                                       | §6.0：全部「读云端 → 判定」走同一个 `observe`；输入是本机已提交的上下文（可用钥匙、受信成员与撤销集合、清单高水位、本流程登记）；按文档种类定义认证方式（恢复封装的来源认证与内容核对分开）；结果带新鲜度，`STALE` 不改任何东西；本机已提交事实授权的既定动作（旧纪元替换、恢复封装来源认证、墓碑清理、续做）单列；用户重置按状态定义 |
| §5.7 换空间的新钥匙                          | 没说崩溃后怎么办                                                           | §3.2、§6.5：新空间 `VK'_0` 在发布任何文档前登记进 `vault_rekey`，重试沿用，切换时转为在用                                                                                                                                                                                                                                             |
| §5.7 撤销边界与被撤销的电脑                  | 没说怎样把被撤销的机器对应到密钥库成员                                     | §4.5、§6.4：成员带机器号 `site`（加入时自报、批准方对名册核对）；§6.5：冻结或切面时按 `site` 把成员分成保留与撤销，持久化为 REKEY 受信依据，新空间的封装只认保留成员                                                                                                                                                                  |
| §5.5 HLC                                     | 「只借用 ADR-019 的 HLC」                                                  | §2.1：只经同步规格 §2.3.1 的 `sync::tx_hlc` / `sync::absorb_hlc`，不直接写 `sync_space.hlc`                                                                                                                                                                                                                                           |
| §5.1 `vault1` 能力                           | 「新能力 `vault1`」                                                        | §5.5：等级 2 = 等级 1 + `vault1`；打开密钥库同步先调同步规格 §6.17.1 的 `sync::require_level(2)`                                                                                                                                                                                                                                      |
| §5.8 LK 封装与备份                           | 没说 keyring 里哪一把钥匙在用                                              | §3.2、§4.4：在用的 LK 版本与 VK、`K_rauth` 的指纹存在库里，钥匙先落盘、后由库事务激活；任何已提交状态只用一把 LK；启动检查按 `sstate` 只查被引用的钥匙                                                                                                                                                                                |
| §5.1 范围开关                                | 没说关闭密钥库同步时条目怎么办                                             | §5.5：`SYNCED` 改 `DETACHED`，不写云端；同步引用与钥匙作为「停用引用」保留，重新打开时仍是成员就直接恢复，否则重新加入                                                                                                                                                                                                                |
| §5.8 用恢复码打开备份                        | 没说打开后同步状态                                                         | §6.6：落到 `OFF`，清掉原电脑的同步引用与成员资格，keyring 只有那一版 LK；退出再打开仍可用，之后照常重新加入                                                                                                                                                                                                                           |
| §3.7 旧值 24 小时                            | 没说存在哪                                                                 | §6.9：只在内存，宿主重启后不再有                                                                                                                                                                                                                                                                                                      |
| §5.9 墓碑清理                                | 没说云端指针怎么办                                                         | §6.13：先以读到的修订号条件删除仍是同一份墓碑的云端指针，再删本机行；云端较新或 CAS 冲突就停                                                                                                                                                                                                                                          |
| 云端文档的多余字段                           | 未定义                                                                     | §0、§4.5.1：不接受也不覆盖，按不兼容或损坏停下（同步规格是保留在 `x`）                                                                                                                                                                                                                                                                |
| §2.2 项目永久删除                            | 没说运行记录怎么办                                                         | §3.3：有活动运行时拒绝；目录没清完的运行行保留到目录删掉                                                                                                                                                                                                                                                                              |
| §3.5 遮罩                                    | 行界与完整原文同时出现                                                     | §6.8：先跨行界匹配，再按行界做长度保护                                                                                                                                                                                                                                                                                                |
