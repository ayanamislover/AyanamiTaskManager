# 密钥库规格（vault v1）

状态：WI-00（ATM-T-1264）r1 初稿，待评审。设计依据是 [ADR-020](./adr/ADR-020-secrets-vault.md)（r4 已通过评审）；后续各 WI 照本文写代码、写测试。本文把 ADR 精确到可以实现，**不改变 ADR「已定」里的任何决定**；与 ADR 文字不一致的地方以本文为准，差异列在 §11。

同步相关的编码一律引用 [多台电脑同步协议规格](./multi-device-sync.md)（下称「同步规格」，按 `multi-device` 分支 `6fa3e570` 的 r2，正在评审；节名不变时以它的最新版为准），本文不另写一套：HLC（同步规格 §2.3）、物理时间（§2.4）、机器号（§2.1）、规范化 JSON 与摘要（§2.6）、文档键前缀 `<D>`（§2.8）、哈希名的算法（§2.9）、密钥与信封 v2（§5.1）、协议等级（§6.17）、换钥流程（§6.15）。

`native/` 指 `apps/desktop/native/`，行号对应本分支 `ayanamislover/secrets-vault`。§9 的向量由两套与 Rust 无关的实现分别算出并逐项比对（见 §9.0）。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「本机条目」指只在这台电脑上的条目；「同步条目」指参与 ADR-020 §5 同步的条目。「成员」指已批准使用同步密钥的电脑。
- 字节串在文中写成小写 hex；`b64url` 是 RFC 4648 §5 的 base64url **不带补位**；`b32c` 见 §2.5。
- 时间：本机库里的时间列沿用现有写法（RFC 3339 UTC 字符串，与 `0001_schema_v1.sql` 一致）；线上的时间是 Unix 毫秒整数；文中「天、小时」按本机单调时钟计算时长。
- JSON：参与摘要或 MAC 的 JSON 一律按同步规格 §2.6 规范化（JCS）；其余 JSON 只要求能被解析，读取方遇到同一 `v` 下不认识的字段**拒绝**（与同步规格「保留在 `x`」不同：密钥库文档里不允许有不认识的字段，理由见 §4.5）。

## 1. 常量总表

实现必须把下表定义成一个模块里的常量（Rust：`vault/src/limits.rs`，新 crate `atm-vault`，见 §10），测试引用常量而不是写死数字。所有「大小」按**明文字节**定义。

| 名称 | 值 | 用在哪 |
| --- | --- | --- |
| `VAULT_FORMAT` | 1 | 全部文档与 AAD 的版本 |
| `KEYRING_FILE` | `<数据目录>/vault/keyring.dpapi` | §3.2 |
| `KEYRING_ENTROPY` | `AyanamiTaskManager/secret-vault/v1` | §3.2 |
| `RUN_DIR` | `<数据目录>/vault/run/` | §6.7 |
| `ENV_MAX` | 65,536 字节，UTF-8，无 NUL | `env` 值 |
| `FILE_MAX` | 2,097,152 字节（2 MiB） | `file` 值 |
| `NAME_MAX` | 128 个字符，`[A-Za-z0-9_.-]` | 条目名 |
| `NOTE_MAX` | 2,048 字节 UTF-8 | 备注 |
| `ITEMS_LOCAL_MAX` | 1,000 | 本机未删除条目数 |
| `SYNC_ITEMS_MAX` | 500 | 同步条目数（`SYNCED`） |
| `SYNC_BYTES_MAX` | 33,554,432 字节（32 MiB） | 同步条目值的字节和 |
| `TOMB_SOFT_MAX` | 10,000 | 墓碑与脱离标记（软上限） |
| `TOMB_PURGE_AGE` | 365 天 | 超过才清 |
| `HISTORY_KEEP` | 30 天 | `vault_item_history` |
| `HISTORY_BYTES_MAX` | 67,108,864 字节（64 MiB） | `vault_item_history` 密文字节和 |
| `AUDIT_KEEP` | 365 天或 20,000 条，先到为准 | `vault_audit` |
| `REQUEST_PENDING_MAX` | 5（每项目） | §5.3 |
| `REQUEST_TTL` | 7 天 | §5.3 |
| `GRANT_NAME` | 1～64 个字符，`[a-z0-9][a-z0-9_-]*` | 授权命令名 |
| `ARGV_MAX` | 64 项，每项 ≤ 4,096 字节 | 固定参数 |
| `EXTRA_ARGS_MAX` | 32 项，每项 ≤ 4,096 字节 | 追加参数 |
| `BINDINGS_MAX` | 32 | 一条授权绑定的条目 |
| `PLAIN_ENV_MAX` | 32 个变量，每个值 ≤ 4,096 字节 | 普通环境变量 |
| `ENV_NAME` | `[A-Za-z_][A-Za-z0-9_]{0,127}` | 变量名 |
| `TIMEOUT_DEFAULT` / `TIMEOUT_MAX` | 600 秒 / 7,200 秒 | §6.7 |
| `RUN_CONCURRENCY` | 4（每台电脑） | §6.7 |
| `CONFIRM_WAIT` | 10 分钟 | 「每次确认」 |
| `PIPE_GRACE` | 5 秒 | 主进程退出后等后代释放管道 |
| `OUTPUT_RING` | 262,144 字节（256 KiB） | 每个运行的输出缓冲 |
| `OUTPUT_CHUNK` | 8,192 字节 | MCP 一次返回的最大输出 |
| `WAIT_MAX` | 50 秒 | MCP 一次调用最长等待 |
| `LINE_MAX` | 65,536 字节 | 遮罩的单行上限 |
| `MASK_MIN` | 6 字节 | 遮罩：编码形式与行片段的最短长度 |
| `GUARD_FULL_MIN` | 8 字节 | 写入防线：完整值 |
| `GUARD_LINE_MIN` | 16 字节 | 写入防线：行片段 |
| `GUARD_BYTES_MAX` | 4,194,304 字节（4 MiB） | 写入防线模式总字节 |
| `GUARD_PATTERNS_MAX` | 20,000 | 写入防线模式数 |
| `GUARD_OLD_KEEP` | 24 小时 | 旧值留在匹配器里的时长 |
| `REVEAL_SECONDS` | 30 秒 | 界面显示后自动遮回 |
| `CLIPBOARD_CLEAR` | 30 秒 | 剪贴板清除 |
| `BODY_GC` | 7 天 | 云端旧正文回收 |
| `MEMBERS_MAX` | 64 | 清单成员（含已撤销记录前的） |
| `JOIN_TTL` | 30 分钟 | 加入申请有效期 |
| `HINT_NAMES_MAX` | 8 | begin 回执提示里的命令名 |
| `KEY_BYTES` / `NONCE_BYTES` / `TAG_BYTES` | 32 / 12 / 16 | §4 |
| `SAS_BITS` | 128 | §4.7 |
| `RECOVERY_PREFIX` | `atmv1:` | §4.8 |

## 2. 标识与编码

### 2.1 引自同步规格的部分

| 东西 | 规则 | 出处 |
| --- | --- | --- |
| `hlc` | 64 位，高 48 位毫秒、低 16 位计数；16 位小写 hex；分配与吸收照同步规格 | 同步规格 §2.3、§2.4 |
| `site` | 机器号 0～9,999；8 位小写 hex | 同步规格 §2.1 |
| JCS | RFC 8785 | 同步规格 §2.6 |
| `<D>` | `atm2/<spaceId>`；键字符集 `^[A-Za-z0-9_./-]{1,200}$` | 同步规格 §2.8 |
| `names` 钥与哈希名算法 | `HMAC-SHA256(names, 输入)` 取 hex 前若干位 | 同步规格 §2.9、§5.1 |
| 外层信封 | 信封 v2，AAD = 逻辑键 UTF-8；可变文档单片、不可变对象 ≤ 48 片 | 同步规格 §5.1 |
| `MUTABLE_MAX_PLAINTEXT` / `OBJECT_MAX_PLAINTEXT` | 114,688 / 4,194,304 字节 | 同步规格 §1 |
| CAS 0 遇 409 | 解密后逐字节比较，相同算成功 | 同步规格 §5.1、ADR-019 §7.1 |

**HLC 的分配**：密钥库的每个本机写事务（§6.1）在提交前按同步规格 §2.3 分配一次 `hlc`，并在同一事务里写回 `sync_space.hlc`；接受一个远端版本时按同步规格 §2.3 吸收。没有加入机器空间时，密钥库不分配 `hlc`（本机条目没有 `vrev`）。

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

| 标识 | 格式 | 说明 |
| --- | --- | --- |
| 条目 ID、授权 ID、申请 ID（本机）、运行 ID、使用记录 ID | 26 位 Crockford ULID（与现有 ID 同一生成器） | 本机库主键 |
| `vdid` | `vd` + hex(SHA-256(身份公钥)) 前 20 位，共 22 个字符 | 电脑的密钥库身份；只由公钥决定 |
| 加入申请 ID `jid` | 16 个系统随机字节的小写 hex（32 位） | `<D>/v/j/<jid>`（§4.5） |
| `V`（条目的文档名） | `HMAC-SHA256(names, "vault:" + 条目 ID)` 的 hex 前 20 位 | 与同步规格 §2.9 的 `E` 同一算法、不同前缀 |
| 正文地址 | hex(SHA-256(`nonce ‖ 密文`)) 64 位 | `<D>/v/c/<地址>`；密文含随机 nonce，所以每次写入的地址都不同 |

### 2.5 `b32c`

Crockford base32 字母表 `0123456789ABCDEFGHJKMNPQRSTVWXYZ`，按字节流从高位起每 5 位一个字符，末尾不足 5 位补 0 位；输出大写、不加补位。解码时先转大写，把 `O` 当 `0`、`I` `L` 当 `1`，去掉 `-` 与空白，然后要求长度正好。

## 3. 数据模型

### 3.1 迁移

全部新表在一个迁移里，文件名取同步迁移 `0002_multi_device_sync.sql`（同步规格 §3）之后的下一个号：`0003_secrets_vault.sql`。迁移只建表与索引，不改任何已有表。

```sql
-- 条目。值与备注只在 cipher 里（§4.4）。sstate 见 §5.1。
CREATE TABLE vault_items (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('env','file')),
  size INTEGER NOT NULL,                 -- 值的明文字节数；DELETED 为 0
  binary INTEGER NOT NULL DEFAULT 0,     -- file 值不是合法 UTF-8 时为 1（不进写入防线）
  sstate TEXT NOT NULL CHECK (sstate IN ('LOCAL','SYNCED','DETACHED','DELETED')),
  vrev TEXT,                             -- 已接受的最高版本（高水位，§2.3）；从未同步过为 NULL
  local_dirty INTEGER NOT NULL DEFAULT 0,-- DETACHED 之后本机又改过
  tomb_local INTEGER NOT NULL DEFAULT 0, -- DELETED 且这次删除只在本机（DETACHED 时删除）
  lk_ver INTEGER,                        -- 加密用的 LK 版本；DELETED 为 NULL
  nonce BLOB, cipher BLOB,               -- DELETED 为 NULL
  last_used_at TEXT,                     -- 写入防线装载顺序（§6.9）
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK ((sstate = 'DELETED') = (cipher IS NULL)),
  CHECK (sstate = 'LOCAL' OR vrev IS NOT NULL)
);
CREATE INDEX ix_vault_items_name ON vault_items(name) WHERE sstate <> 'DELETED';

-- 被覆盖、被删除、换钥时未纳入的旧值。
CREATE TABLE vault_item_history (
  id TEXT PRIMARY KEY,
  item_id TEXT NOT NULL,                 -- 不设外键：条目行可能已经不在
  name TEXT NOT NULL, kind TEXT NOT NULL,
  vrev TEXT,                             -- 这一版的版本号（本机条目为 NULL）
  reason TEXT NOT NULL CHECK (reason IN ('OVERWRITTEN','DELETED','DETACHED_LOCAL','REKEY','RECONCILE')),
  source_site INTEGER,                   -- 覆盖它的版本的 site（提示用）
  lk_ver INTEGER NOT NULL, nonce BLOB NOT NULL, cipher BLOB NOT NULL,
  bytes INTEGER NOT NULL,                -- length(cipher)，容量统计用
  pinned INTEGER NOT NULL DEFAULT 0,     -- 换钥进行中被自有写入记录引用（§6.13）
  created_at TEXT NOT NULL, expires_at TEXT NOT NULL
);
CREATE INDEX ix_vault_history_expiry ON vault_item_history(pinned, created_at);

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

-- 运行。不存输出与追加参数。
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

-- 同步：本机所知的成员。
CREATE TABLE vault_devices (
  vdid TEXT PRIMARY KEY, pk BLOB NOT NULL, name TEXT NOT NULL,
  trust TEXT NOT NULL CHECK (trust IN ('SELF','DIRECT','MANIFEST')),
  approved_by TEXT, via TEXT NOT NULL CHECK (via IN ('ANCHOR','SAS','RECOVERY')),
  joined_at TEXT NOT NULL, revoked_at TEXT
);

-- 同步：单行状态。
CREATE TABLE vault_meta (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  sstate TEXT NOT NULL CHECK (sstate IN ('OFF','JOINING','ACTIVE','REKEYING')),
  space_id TEXT, epoch INTEGER, manifest_ver INTEGER NOT NULL DEFAULT 0,
  jid TEXT, join_expires_at TEXT,
  rpk BLOB, rv INTEGER,                  -- 当前恢复公钥与版本
  rauth_pending INTEGER NOT NULL DEFAULT 0, -- 换空间后还没有 K_rauth(S)（§6.6）
  lk_wrap_json TEXT,                     -- 本机 LK 的恢复封装（§4.6），随整库备份
  updated_at TEXT NOT NULL
);

-- 同步：每个条目本机最近一次自有写入（ADR-020 §5.7）。
CREATE TABLE vault_own_writes (
  item_id TEXT PRIMARY KEY,
  vrev TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('active','deleted','detached')),
  history_id TEXT,                       -- active 且已被覆盖时，正文所在的历史行；仍是当前值时为 NULL
  uploaded INTEGER NOT NULL DEFAULT 0
);

-- 同步：待上传的文档。外层明文一次生成、原样重传（§6.3）。
CREATE TABLE vault_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  doc_key TEXT NOT NULL,                 -- 不含 <D> 的逻辑键，如 v/i/<V>
  space_id TEXT NOT NULL,
  mutable INTEGER NOT NULL,              -- 1：按修订号 CAS；0：CAS 0
  plaintext BLOB NOT NULL,               -- 外层信封里的明文（§4.5 的 JSON）
  item_id TEXT, vrev TEXT,
  state TEXT NOT NULL CHECK (state IN ('PENDING','DONE')),
  created_at TEXT NOT NULL
);
CREATE INDEX ix_vault_outbox_pending ON vault_outbox(state, seq);

-- 换钥：冻结时的快照（§6.5）。
CREATE TABLE vault_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINER')),
  step TEXT NOT NULL,
  old_space TEXT NOT NULL, new_space TEXT,
  bv_json TEXT NOT NULL,                 -- [{id, r, s}]，按 id 排序
  created_at TEXT NOT NULL
);
CREATE TABLE vault_rekey_items (         -- 冻结时 SYNCED/DELETED/DETACHED 行的拷贝
  id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, sstate TEXT NOT NULL,
  vrev TEXT NOT NULL, lk_ver INTEGER, nonce BLOB, cipher BLOB
);
```

### 3.2 `keyring.dpapi`

- 文件 = `CryptProtectData(明文, entropy = KEYRING_ENTROPY, 无提示, CRYPTPROTECT_UI_FORBIDDEN)` 的输出原样字节。DPAPI 入口改成显式传 entropy（`native/sync/src/dpapi.rs:7` 目前写死同步的 entropy，WI-01 改成参数；同步那一处传原值，密文不变）。
- 明文是 JCS 的 JSON：

```json
{
  "v": 1,
  "lk": [{ "ver": 1, "key": "<b64url 32 字节>" }],
  "id": { "sk": "<b64url 32 字节>", "pk": "<b64url 32 字节>" },
  "vk": [{ "space": "<spaceId>", "e": 0, "key": "<b64url 32 字节>" }],
  "rauth": [{ "space": "<spaceId>", "key": "<b64url 32 字节>" }]
}
```

- `lk`：**保留全部版本**（同一台电脑恢复旧备份要用旧 LK）；`ver` 从 1 递增；当前版本是最大的。
- `id`：密钥库身份，打开同步时生成；没打开过为 `null`。
- `vk`：只保留当前空间未退役的纪元；换纪元或换空间后，旧的在新状态提交之后删除。
- `rauth`：只保留当前空间的那一把（§6.6）；换空间后旧的删除。
- 写入：写 `keyring.dpapi.<pid>.tmp`，`FlushFileBuffers`，再 `MoveFileExW(…, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`；目录与文件设仅当前用户 + SYSTEM 的受保护 ACL（`D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;<用户 SID>)`，目录带继承标志，文件不带）。
- 打开时自检：对 16 个随机字节做一次 protect→unprotect 往返，且密文里不含这 16 个字节；失败 → 整个密钥库 `VAULT_UNAVAILABLE`。文件存在但解不开（换了 Windows 用户或电脑）→ 同样不可用，界面提示「用恢复码打开」（§6.6）。
- **与库的一致性**：钥匙变化（新 LK、新 VK、新 `rauth`）必须先写 keyring、再提交引用它的库事务；库事务失败时 keyring 里多出的钥匙无害（下次启动不清理，体积可忽略）。反过来的顺序不得出现（库里引用了 keyring 里没有的钥匙）。

### 3.3 不进的路径

这些表**不得**被下列路径读写，各有守卫（ADR-020 §2.2）：

| 路径 | 规则 | 守卫 |
| --- | --- | --- |
| `events`、`global_feed`、`search_docs` | 密钥库服务不调用 `store/src/events.rs`、`store/src/search.rs` 的写入函数 | 扫描 `vault` 模块与 `service/src/vault/` 的调用 |
| 项目导出 | 最终包里每张 `vault_*` 表零行（`package.rs:372` 建库会带空表） | 从有密钥库数据的源库导出，枚举包里全部 `vault_*` 表；阳性对照复制一行 |
| 按范围恢复 | `restore.rs:33` 的 `PROJECT_TABLES` 与知识恢复的表清单不含 `vault_` | 静态断言 |
| ADR-019 账本捕获 | 同步规格 §3.3 的触发器生成器的表清单不含 `vault_` | 静态断言 + 开同步后改条目，发件表无记录 |
| 项目永久删除 | 与现有写法一致（`store/src/purge.rs:597-602` 逐表 `DELETE`，库里不用 `ON DELETE CASCADE`）：同一事务删除该项目的 `vault_grants`、`vault_requests`、`vault_runs`；条目不属于项目，不动 | purge 用例断言三张表无残留 |
| settings 表、`daemon.json`、状态接口 | 不含任何钥匙或值 | 沿用 `native/sync/tests/connector.rs:139`、`:162` 的写法 |

## 4. 加密格式

### 4.1 密钥与派生

全部 HKDF 都是 HKDF-SHA256，输出 32 字节；`salt`、`info` 是字符串时取 UTF-8。

| 钥 | 输入 | salt | info |
| --- | --- | --- | --- |
| 本机条目钥 `K_local` | LK | `atm-vault-local/v1` | `item` |
| 同步子钥 `K_item` / `K_ptr` / `K_meta` | VK_e | `lp("atm-vault-sync/v1", spaceId, e)` | `item` / `ptr` / `meta` |
| 封装钥 `K_wrap` | X25519 共享秘密（32 字节） | `atm-vault-wrap/v1` | 该封装的 AAD 字节（§4.3） |
| 恢复私钥 `rsk` | R（32 字节） | `atm-vault-recovery/v1` | `x25519` |
| 恢复认证钥 `K_rauth(S)` | R | `atm-vault-rauth/v1` | spaceId `S`（24 位 hex 字符串） |

- LK、VK、身份私钥、R、`wid`、`jid`、nonce、临时私钥：一律取系统随机源（同 `sync-protocol/src/crypto.rs` 的 `random_bytes`），取不到就拒绝这次操作，不退回别的来源。
- X25519 私钥按 RFC 7748 使用（钳位由 X25519 函数完成，存的是原始 32 字节）。共享秘密全零（对方给的是低阶点）→ 拒绝。
- `names` 钥按同步规格 §5.1 由空间密钥派生，只用来算 `V`（§2.4）。

### 4.2 AEAD

- AES-256-GCM，nonce 12 字节（系统随机，每次加密新取），tag 16 字节。
- **密封值** `sealed = nonce ‖ ciphertext ‖ tag`。库里拆成 `nonce` 与 `cipher`（= `ciphertext ‖ tag`）两列；线上 JSON 用 `n` = b64url(nonce)、`c` = b64url(ciphertext ‖ tag)。
- 解密先取 AAD（§4.3，全部字段解密前可得），认证失败一律当作「没有这份文档」，不报给 Agent，只记诊断。

### 4.3 AAD 与 MAC 的字节编码

都是 `lp(…)`（§2.2）。第一个字段是标签，标签里带格式版本。

| 用途 | 字段（按顺序） | 解密前从哪来 |
| --- | --- | --- |
| 本机条目 | `"vault-local-item/1"`, 条目 ID, `lk_ver`, `kind` | 库里同一行 |
| 指针 | `"vault-ptr/1"`, spaceId, e, `"v/i/" + V` | 文档键与外层明文的 `e` |
| 清单 | `"vault-meta/1"`, spaceId, e, `"v/m"` | 同上 |
| 正文 | `"vault-item/1"`, spaceId, e, 条目 ID, `vrev` | 条目 ID 与 `vrev` 取自**已认证**的指针 |
| 成员封装 | `"vault-wrap-member/1"`, spaceId, e, 发送方公钥, 接收方公钥 | 发送方公钥在封装文档明文里；接收方是自己 |
| VK 的恢复封装 | `"vault-wrap-recovery-vk/1"`, spaceId, e, `rv`, 临时公钥, 恢复公钥 | 封装文档明文里 |
| LK 的恢复封装 | `"vault-wrap-recovery-lk/1"`, spaceId, `vdid`, `lk_ver`, `rv`, 临时公钥, 恢复公钥 | `vault_meta.lk_wrap_json` 明文里 |

**恢复 MAC**：`mac = HMAC-SHA256(K_rauth(S), lp("vault-rmac/1", AAD, nonce ‖ ciphertext ‖ tag))`，hex 64 位。VK 与 LK 的恢复封装都带；`S` 就是 AAD 里的 spaceId。验证用常量时间比较，**先验 MAC 再解封装**。

封装（三种）的明文是 32 字节原始钥匙，AEAD 钥 = `K_wrap`（HKDF info 就是这一行的 AAD 字节），AEAD 的 AAD 也是同一串字节。所以 `key_kind`（`vk` / `lk`）、空间、纪元或电脑与 `lk_ver` 同时绑在钥匙派生、AEAD 与 MAC 上，互换任何一项都解不开或验不过（§9.6 有互换向量）。

### 4.4 本机条目密文

- 明文 = JCS `{"note": 备注, "v": 1, "value": b64url(值字节)}`。
- `vault_items.nonce`、`cipher` = §4.2；钥 `K_local`（当前 LK 版本）；AAD = §4.3「本机条目」。
- 历史行（`vault_item_history`）与快照行（`vault_rekey_items`）用同一格式、同一 AAD（条目 ID 是原条目的 ID）。
- 轮换 LK：一个写事务里把 `vault_items`、`vault_item_history`、`vault_rekey_items` 全部行用新版本重新加密，`lk_ver` 改成新版本。

### 4.5 云端文档

全部在 `<D>/v/` 下，外层是同步规格 §5.1 的信封 v2。下表是**外层明文**（一律 JCS）。字段全部必需；同一 `v` 下出现不认识的字段**拒绝**这份文档（密钥库文档里出现多余字段只可能是伪造或版本错配，不值得保留）。

| 键 | 写法 | 外层明文 | 内层明文（AEAD 之后） |
| --- | --- | --- | --- |
| `v/m` | 可变，按修订号 CAS | `{"c","e","k":"vm","n","v":1}` | 清单，见下 |
| `v/j/<jid>` | CAS 0 | `{"at","jid","k":"vj","name","pk","v":1,"vdid"}` | — |
| `v/w/<e>/<vdid>` | CAS 0 | `{"c","e","fpk","from","k":"vw","n","to","v":1}` | 32 字节 VK_e |
| `v/r/<e>.<rv>` | CAS 0 | `{"c","e","epk","k":"vr","mac","n","rpk","rv","v":1}` | 32 字节 VK_e |
| `v/i/<V>` | 可变，按修订号 CAS | `{"c","e","k":"vi","n","v":1}` | 指针，见下 |
| `v/c/<地址>` | CAS 0 | `{"c","e","k":"vc","n","v":1}` | 正文，见下 |

- `pk`、`fpk`、`epk`、`rpk` 是 b64url 的 32 字节公钥；`at` 是 Unix 毫秒；`name` ≤ 64 个字符（电脑名）；`from`、`to`、`vdid` 是 §2.4 的 `vdid`，读取方必须核对 `vdid` 与对应公钥相符。
- **指针**内层：`{"b": 正文地址 | null, "id": 条目 ID, "r": vrev, "s": "active" | "deleted" | "detached", "v": 1}`；`s = "active"` 时 `b` 必须非空，其余必须为 `null`。
- **正文**内层：`{"id", "kind", "name", "note", "v": 1, "value": b64url(值字节)}`。
- **清单**内层：

```json
{
  "v": 1,
  "ver": 7,
  "level": 1,
  "members": [
    { "id": "vd…", "pk": "<b64url>", "name": "台式机", "by": null, "via": "anchor", "at": 1765400000000 },
    { "id": "vd…", "pk": "<b64url>", "name": "笔记本", "by": "vd…", "via": "sas", "at": 1765400100000 }
  ],
  "revoked": [],
  "rpk": "<b64url> | null",
  "rv": 1,
  "rauth": "<b64url 32 字节> | null"
}
```

  `members` 按 `id` 排序，最多 `MEMBERS_MAX`；`via` ∈ `anchor` / `sas` / `recovery`；`rauth` 是当前空间的 `K_rauth(S)`（§6.6），换空间后用户补输入恢复码之前为 `null`；`rpk` 与 `rv` 是当前恢复公钥与版本，没有恢复码时 `rpk = null`、`rv = 0`。
- **大小**：正文内层最大约 2,799,000 字节（值 2 MiB 经 b64url 2,796,203 字节，加名字 ≤ 512、备注 ≤ 2,048 与字段）；外层再经 b64url 约 3,732,000 字节，低于 `OBJECT_MAX_PLAINTEXT`（4,194,304）。指针外层约 400 字节；清单 64 个成员约 30 KB，低于 `MUTABLE_MAX_PLAINTEXT`。写入方按明文检查，不会在上传时才超限。

### 4.6 封装

| 封装 | 发送方私钥 | 接收方公钥 | 存在哪 |
| --- | --- | --- | --- |
| 成员封装 | 发送方的身份私钥（静态） | 接收方身份公钥 | `v/w/<e>/<vdid>` |
| VK 的恢复封装 | 每次新取的临时私钥 | 恢复公钥 | `v/r/<e>.<rv>`，带 `mac` |
| LK 的恢复封装 | 每次新取的临时私钥 | 恢复公钥 | `vault_meta.lk_wrap_json`，带 `mac` |

`lk_wrap_json` = JCS `{"c","epk","k":"lr","lk_ver","mac","n","rpk","rv","space","v":1,"vdid"}`。接收方解开成员封装时，要求 `fpk` 是本机 `vault_devices` 里未撤销的成员（`DIRECT` 或 `MANIFEST`）。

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

### 5.1 条目（`vault_items.sstate`）

| 从 | 事件 | 到 | 同时做 |
| --- | --- | --- | --- |
| （无） | 新建，不同步 | `LOCAL` | — |
| （无） | 新建，勾选同步 | `SYNCED` | 新 `vrev`；自有写入记录；上传 |
| `LOCAL` | 改值 / 改名 / 改备注 | `LOCAL` | 旧值进历史 `OVERWRITTEN` |
| `LOCAL` | 勾选同步 | `SYNCED` | 新 `vrev`；上传 |
| `LOCAL` | 删除 | （行删除） | 值进历史 `DELETED` |
| `SYNCED` | 本机改 | `SYNCED` | 新 `vrev`；旧值进历史；上传 |
| `SYNCED` | 本机删除 | `DELETED` | 新 `vrev`；`deleted` 指针；值进历史 |
| `SYNCED` | 本机停止同步 | `DETACHED` | 新 `vrev`；`detached` 指针 |
| `SYNCED` | 收到较新 `active` | `SYNCED` | 吸收 HLC；本机旧值进历史（`OVERWRITTEN`，记 `source_site`） |
| `SYNCED` | 收到较新 `deleted` | `DELETED` | 值进历史 |
| `SYNCED` | 收到较新 `detached` | `DETACHED` | — |
| `DETACHED` | 本机改 | `DETACHED` | `local_dirty = 1`；不上传，不改 `vrev` |
| `DETACHED` | 本机「重新同步」 | `SYNCED` | 新 `vrev`；当前值作为 `active` 上传；`local_dirty = 0` |
| `DETACHED` | 收到较新 `active` | `SYNCED` | `local_dirty = 1` 时本机值进历史 `DETACHED_LOCAL`；提示 |
| `DETACHED` | 收到较新 `deleted` | `DELETED` | 值进历史 |
| `DETACHED` | 本机删除 | `DELETED` | `tomb_local = 1`；不上传；值进历史 |
| `DELETED` | 收到较新 `active` | `SYNCED` | `tomb_local = 0`；提示「已删除的条目被另一台电脑恢复」 |
| `DELETED` | 收到较新 `detached` | `DELETED` | 只推进 `vrev` |

- 「较新」= 指针的 `vrev` 大于本行 `vrev`；不大于的一律忽略（§6.2）。
- `DELETED` 行保留到 §6.13 的墓碑清理；它的 `vrev` 是回放防线。
- 本机写入都在一个写事务里完成（§6.1）。

### 5.2 授权命令

授权行只有两个持久状态：`ACTIVE`、`REVOKED`（终态）。能不能运行由下面的条件现算，`list` 与错误都给出第一条不满足的原因：

| 序 | 条件 | 不满足时的 `status` / 错误 `reason` |
| --- | --- | --- |
| 1 | `status = ACTIVE` | `REVOKED` |
| 2 | `approved_digest = def_digest` | `NEEDS_APPROVAL` |
| 3 | `expires_at` 为空或晚于现在 | `EXPIRED` |
| 4 | `session_id` 为空，或等于发起会话且会话未关闭 | `SESSION` |
| 5 | 每个绑定的条目存在且 `sstate ∈ {LOCAL, SYNCED, DETACHED}` | `MISSING_ITEM`（条目正在同步下载时 `SYNCING`） |
| 6 | `program`（以及 `interpreter`）文件存在 | `INVALID_PROGRAM` |
| 7 | 密钥库可用 | `VAULT_UNAVAILABLE` |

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

| 从 | 事件 | 到 |
| --- | --- | --- |
| `OFF` | 本机是空间里第一台打开密钥库同步的（`v/m` 不存在） | `ACTIVE`（锚，§6.4） |
| `OFF` | `v/m` 已存在，用户点「使用同步的密钥」 | `JOINING` |
| `JOINING` | 收到给本机的成员封装、用户在本机确认核对码 | `ACTIVE` |
| `JOINING` | 满 `JOIN_TTL` 或用户取消 | `OFF` |
| `OFF` | 用恢复码加入（§6.6） | `ACTIVE` |
| `ACTIVE` | ADR-019 撤销第 1 步冻结（发起方）或粘贴新配对码切面（保留方） | `REKEYING` |
| `REKEYING` | §6.5 的切换事务提交 | `ACTIVE`（新空间） |
| `ACTIVE` | 用户关闭密钥库同步 | `OFF`（全部 `SYNCED` 条目改 `DETACHED`，不写云端；钥匙保留在 keyring） |

`rauth_pending` 是独立标志（§6.6）。`JOINING` 与 `OFF` 时不读写任何 `v/` 文档，只有 `JOINING` 读 `v/w/<e>/<自己的 vdid>` 与 `v/m`。

## 6. 算法

### 6.1 本机写入

条目的每次本机修改（新建、改、删、勾选同步、停止同步、重新同步）是**一个**写事务（`store.run_write`），顺序固定：

```text
1  写入防线检查名字与备注（§6.9）；上限检查（§1）
2  若这次写入涉及同步（结果状态是 SYNCED、DELETED 且 tomb_local = 0、DETACHED 且来自 SYNCED）：
     hlc ← 同步规格 §2.3 分配（写回 sync_space.hlc）；wid ← 16 随机字节；vrev ← (hlc, site, wid)
3  旧值（若有）进 vault_item_history（§5.1 表的 reason）
4  写 vault_items（新值用当前 LK 加密，§4.4）
5  若第 2 步分配了 vrev：
     vault_own_writes ← upsert (item_id, vrev, state, history_id = NULL, uploaded = 0)
     若 vault_meta.sstate = ACTIVE：按 §4.5 生成文档（active 时先正文、后指针），外层明文写进 vault_outbox（PENDING）
     若 sstate = REKEYING：不生成文档，切换时补（§6.5）
6  使用记录（§6.14）
提交；提交后通知匹配器重建（§6.9）与上传器（§6.3）
```

收到远端版本把本机自有的 `active` 版本覆盖掉时（§6.2 第 5 步），若 `vault_own_writes` 里该条目的 `vrev` 等于被覆盖的本机版本，同一事务把它的 `history_id` 设成刚写的历史行。

### 6.2 接收

连接器按同步规格 §6.10 的方式（变更流 + 每日按前缀核对）发现 `v/` 下的变化；密钥库只处理 `v/m`、`v/w/<e>/<自己>`、`v/r/…`（仅恢复时）、`v/i/…`、`v/c/…`。

**指针**（ADR-020 §5.5 的接收顺序，逐条对应）：

```text
1  读外层（同步规格 §5.1 解封）；外层明文按 §4.5 校验字段，多余或缺少 → 丢弃
2  按外层 e 找本机 keyring 的 VK_e；没有 → 丢弃（若 e 大于本机纪元，触发读 v/w/<e>/<自己> 与 v/m）
3  K_ptr(e)、AAD = §4.3「指针」，AEAD 解开；失败 → 丢弃
4  内层校验：id 的 V 与文档键一致；s 与 b 的组合合法（§4.5）
5  比较 r 与本机该条目的 vrev（没有这一行视为 −∞）：
     r < vrev → 丢弃（回放、旧版本）
     r = vrev → 同一版本：若 e 更新（换纪元后的重新加密），核对正文明文与本机一致后只记下新地址；
               若正文明文不一致 → 完整性错误，保留本机，记诊断 VAULT_INTEGRITY
     r > vrev → 继续
6  s = active：取 v/c/<b>；外层校验；SHA-256(nonce ‖ c) = b；K_item(e)、AAD = §4.3「正文」（用指针的 id 与 r）解开；
   正文 id 等于指针 id；kind、name、value 合法（§1 的上限）；任一项不符 → 丢弃（正文暂时读不到 → 稍后重试，不改状态）
7  一个写事务：吸收 HLC（同步规格 §2.3）；按 §5.1 表改行；旧值进历史；§6.1 末段的 own_writes 处理；提交；通知匹配器
```

**清单**：解开（`K_meta(e)`，AAD §4.3「清单」）后，`ver ≤ vault_meta.manifest_ver` → 忽略；否则校验（成员 `id` 与 `pk` 相符、`MEMBERS_MAX`、本机在 `members` 里），一个写事务里：更新 `vault_devices`（新成员 `MANIFEST`；已有的 `DIRECT` 不降级）、`manifest_ver`、`rpk`/`rv`，`rauth` 非空时写进 keyring（先写 keyring，§3.2）；然后按 §6.6 的触发条件检查 LK 封装。

### 6.3 上传

按 `vault_outbox.seq` 顺序：

- **不可变**（`v/c/…`、`v/w/…`、`v/r/…`、`v/j/…`）：CAS 0。409 → 读出、解封外层、与本地 `plaintext` 逐字节比较：相同算成功；不同 → `v/c/` 的地址由密文决定，不可能不同，记完整性错误；其余（`v/w`、`v/r`）说明别人已写过同一键，读出验证后视同成功。
- **指针**：读当前文档（含修订号）。不存在 → 以修订号 0 CAS 创建。存在 → 按 §6.2 第 1～4 步认证；认证失败（伪造或损坏）→ 用自己的覆盖（CAS 当前修订号）；认证通过且其 `r ≥` 自己的 `vrev` → **不覆盖**，本条标 `DONE`（对方较新，接收流程会处理）；否则 CAS 覆盖。409 → 从头再来。成功后：`vault_own_writes.uploaded = 1`；被换掉的旧正文地址（若是本机写的）记进回收队列，`BODY_GC` 之后删除。
- **清单**：CAS 循环：读、认证、合并（成员按 `id` 并集；`revoked` 并集；`ver = max(两边) + 1`；`rpk`/`rv`/`rauth` 取 `rv` 较大的一方），写。
- 一份文档的 `plaintext` 一次生成，重传原样发送（同步规格 §5.1 的 CAS 0 比较靠它）；换纪元（§6.6）时，尚未上传的旧纪元文档作废，按新纪元重新生成。

### 6.4 打开同步与加入

**锚**（空间里第一台）：生成身份（若没有）、VK_0；写 keyring；`v/m` 以修订号 0 CAS 创建，内层 `{ver: 1, members: [自己, via anchor], revoked: [], rpk: null, rv: 0, rauth: null}`；409 → 已有锚，转「加入」。成功后 `sstate = ACTIVE`、`epoch = 0`，`vault_devices` 写自己（`SELF`）。

**加入**（申请方）：

```text
1  生成身份（若没有）；jid ← 16 随机字节；CAS 0 写 v/j/<jid>：{at, jid, name, pk, vdid}
   vault_meta: sstate = JOINING, jid, join_expires_at = now + JOIN_TTL
2  轮询 v/w/<e>/<自己的 vdid>（e 取 v/m 外层的 e）
3  收到封装：fpk 对应的 vdid = from；算 sas(level, spaceId, jid, 自己的 pk, fpk) 显示，用户在本机确认「一致」
   不一致或用户取消 → sstate = OFF；删除 v/j/<jid>（尽力）
4  K_wrap（§4.1，AAD §4.3「成员封装」，发送方 = fpk，接收方 = 自己）解出 VK_e；写 keyring
5  读 v/m，按 §6.2 认证；要求 members 含自己与 from；一个写事务：vault_devices（from 为 DIRECT，其余 MANIFEST，自己 SELF）、
   sstate = ACTIVE、epoch、manifest_ver
6  拉取全部 v/i/（§6.2）
```

**批准**（任一成员，USER）：列出 `JOIN_TTL` 之内、`vdid` 与 `pk` 相符的 `v/j/*`；用户打开一条时显示 `sas(level, spaceId, jid, 申请方 pk, 自己的 pk)`；用户点「一致，批准」时**重新读一次**这条申请，`jid`、`pk` 与显示时相同才继续；写 `v/w/<e>/<申请方 vdid>`（发送方 = 自己的身份私钥）；CAS 合并清单加入申请方（`by` = 自己，`via = sas`）；`vault_devices` 写申请方（`DIRECT`）；使用记录 `DEVICE_APPROVE`。

### 6.5 撤销与撤销边界 BV

接在同步规格 §6.15 上，密钥库的部分在各步「同时」做；任何一步失败记进 `vault_rekey.step` 稍后重试，**不阻止**同步规格的撤销完成。

**发起方**：

```text
冻结（与同步规格 §6.15.1 第 1 步同一个写事务）:
  BV = [{id, r: vrev, s}]，取本机全部 sstate ∈ {SYNCED, DELETED(tomb_local=0), DETACHED} 且 vrev 非空的行，按 id 排序
  vault_rekey ← (INITIATOR, step = FROZEN, old_space, bv_json = BV)；vault_rekey_items ← 这些行的拷贝
  vault_item_history 中被 vault_own_writes.history_id 引用的行 pinned = 1
  vault_meta.sstate = REKEYING；此后不读写旧空间任何 v/ 文档
建新空间（同步规格 §6.15.1 第 3 步之后，新空间密钥已有）:
  VK'_0 ← 随机；写 keyring
  若用户在确认框里输入了恢复码：K_rauth(S') ← 派生（§4.1），写 keyring，并给 VK'_0 写恢复封装（§4.6）
  对 vault_rekey_items 每一行：用 LK 解开，按原 vrev 用新子钥生成正文与指针（vrev 不变，不分配新 hlc）
  v/m：ver 1，members = 旧成员 − 被撤销，revoked = 旧 revoked ∪ {被撤销}，rauth = K_rauth(S') 或 null，rpk/rv 照旧
  给每个保留成员写 v/w/0/<vdid>
切换（一个写事务）:
  vault_meta ← (space_id = S', epoch = 0, manifest_ver = 1, sstate = ACTIVE, rauth_pending = 恢复码未输入 ? 1 : 0)
  冻结之后本机的自有写入（vault_own_writes 中 uploaded = 0 的）按新纪元生成文档进 vault_outbox
  pinned 归零；删除 vault_rekey、vault_rekey_items
提交后：删除 keyring 里旧空间的 vk 与 rauth
```

**保留方**（在用户粘贴新配对码、同步规格 §6.15.2 切面之后开始；与同步的重建分开做，各自一个写事务）：

```text
切面（与同步规格 §6.15.2 切面同一个写事务）:
  vault_meta.sstate = REKEYING；vault_rekey ← (RETAINER, step = CUT, old_space, bv_json = 本机当前同步状态)
  pinned 规则同发起方；此后不读写旧空间 v/ 文档
准备（事务外，可以很久）:
  等 v/w/0/<自己>：from 必须是本机 vault_devices 里未撤销的成员；解出 VK'_0；读 v/m 认证；
  读新空间全部 v/i 与正文，按 §6.2 认证，得到 base[id] = (r, s, 正文)
  发起方的新空间密钥库还没建好 → 一直等（本机照常使用密钥，运行不受影响）
重建（一个写事务）:
  对 ids = base 的键 ∪ 本机 vrev 非空的行:
    own = vault_own_writes[id]，且 own.vrev > base[id].r（base 没有这个 id 时视为 −∞），
          且（own.state ≠ active，或正文可得：history_id 指向的历史行，或本机当前行的 vrev = own.vrev）
    result = own 存在 ? own : base[id]
    result 不存在（本机有、新空间没有、也不是自有写入）→ 本机这一版进历史 REKEY，删除这一行
    否则：本机行与 result 不同 → 本机这一版进历史 REKEY；本机行 ← result
          result 是 own → 按新纪元生成文档进 vault_outbox，own.uploaded = 0
  vault_meta ← (space_id = S', epoch = 0, manifest_ver, sstate = ACTIVE, rauth_pending = v/m.rauth 为 null ? 1 : 0)
  vault_devices 按新清单重建（被撤销的标 revoked_at）；pinned 归零；删除 vault_rekey
提交后：删除 keyring 里旧空间的 vk 与 rauth
```

- **基准是新空间里已认证的状态**，而不只是 BV：新空间里除了 BV，还可能有发起方冻结后的自有写入、别的保留方已补传的自有写入；它们都只能由持新空间钥匙的成员写出，所以都可信。BV 只决定发起方最初写什么（ADR-020 §5.7 第 3 步）。
- 只记最近一次自有写入就够：同一台电脑的 `vrev` 单调递增（ADR-020 §5.7）。
- 「本机有、新空间没有」的行，是别的电脑写的、发起方没收到的版本；按 ADR-020 §5.7 只进历史（`REKEY`），用户可「恢复这一版」（一次新的本机写入）。
- `LOCAL` 行（从未同步）不参与。

### 6.6 恢复码

| 动作 | 步骤 |
| --- | --- |
| **生成**（USER，同步 `ACTIVE`） | R ← 随机；显示恢复码（§4.8），用户输入最后一组 5 个字符确认已抄下；`rsk`、`rpk`、`K_rauth(S)` 派生；先写 keyring（`rauth`）；CAS 合并清单：`rpk`、`rv + 1`、`rauth`；写 `v/r/<e>.<rv>`；本机 LK 封装（§4.6）写 `vault_meta.lk_wrap_json`；内存里的 R、`rsk` 清零 |
| **更换**（USER） | 同「生成」，另加同空间换纪元：VK_{e+1} ← 随机；全部 `SYNCED`/`DELETED`/`DETACHED` 的指针与正文按新纪元重写（`vrev` 不变）；给全部未撤销成员写 `v/w/<e+1>/…`；清单 `e+1`；各电脑看到新纪元与新 `rv` 后：轮换 LK（§4.4）并重做 LK 封装；成员拿到 VK_{e+1} 后丢弃 VK_e |
| **撤销时输入** | §6.5 发起方「建新空间」；跳过则 `rauth_pending = 1` |
| **补输入**（USER，`rauth_pending = 1`） | 解析恢复码；要求 `rpk(R)` 等于清单的 `rpk`（不等 → `VAULT_RECOVERY_CODE_MISMATCH`）；派生 `K_rauth(S)`；写 keyring；CAS 清单写 `rauth`；写 `v/r/<e>.<rv>`；`rauth_pending = 0`；各电脑经清单拿到 `rauth` 后重做 LK 封装 |
| **用恢复码加入**（新电脑，已加入同步空间 S） | 解析恢复码 → R；派生 `rsk`、`K_rauth(S)`；读 `v/m` 外层得 `e`；列出 `v/r/<e>.*`，逐个**先验 `mac` 再解**；都不通过 → `VAULT_RECOVERY_NOT_FOUND`；解出 VK_e 后认证清单，要求 `rpk = rpk(R)` 且 `rv` 与封装一致；界面列出成员与纪元请用户确认；生成身份，CAS 合并清单加入自己（`by = null`，`via = recovery`）；成员全部 `MANIFEST`；`sstate = ACTIVE` |
| **用恢复码打开备份**（换了电脑或用户、keyring 解不开） | 解析恢复码；读恢复出来的库里的 `vault_meta.lk_wrap_json`；`rpk` 与 `rpk(R)` 相符；用其中 `space` 派生 `K_rauth`，先验 `mac` 再解出 LK（`lk_ver`）；新建 keyring（只有这一版 LK）；库里同步状态：`vault_meta.sstate = OFF`，`SYNCED` 行改 `DETACHED`（这台电脑没有原身份，要重新加入） |

**LK 封装的重做条件**（任一发生就重做，ADR-020 §5.8）：空间变化、拿到当前空间的 `K_rauth`、`lk_ver` 变化、`rv` 变化。`rauth_pending = 1` 期间不能重做：轮换 LK 或批准新电脑时界面提示「先输入恢复码，否则之后的备份暂不能用恢复码打开」；`lk_wrap_json` 保留旧的（只对 `lk_ver` 未变的备份有效）。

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

| 崩溃发生在 | 库里看到的 | 处置 |
| --- | --- | --- |
| 第 2 步提交前 | 没有这条运行 | 无事可做（没有明文离开过） |
| 第 2～3 步 | `STARTING`，`dir_state = PLANNED` | 删 `dir_path`（可能有部分文件）；`INTERRUPTED`；`dir_state = REMOVED` 或 `REMOVE_FAILED` |
| 第 3～6 步 | `STARTING`，`PRESENT` | 进程若已创建，已随 Job 关闭被结束（挂起中也一样，因为创建时就在 Job 里）；删目录；`INTERRUPTED` |
| 第 6 步之后 | `RUNNING` | 同上 |
| `WAITING_USER` | — | `INTERRUPTED`（没有明文离开过） |
| 任何时候 | `REMOVE_FAILED` | 每次启动与每小时重试删除；界面显示路径 |

`RUN_DIR` 下有、但 `vault_runs` 里没有 `PLANNED`/`PRESENT`/`REMOVE_FAILED` 记录的目录：不动，只在诊断里列出（第 2 步之前不会创建目录）。

**输出缓冲**：每个运行一个 `OUTPUT_RING` 字节的环；每次写入记全局字节偏移。读取 `since = s`：返回 `[max(s, 环起点), 当前末尾)` 的字节、`from`、`next`、`dropped = max(0, 环起点 − s)`；MCP 每次最多 `OUTPUT_CHUNK` 字节（从 `from` 起），CLI 不限。运行结束 10 分钟后释放缓冲。

### 6.8 遮罩

- 输入：运行注入的全部值（`env` 与 `file` 的字节）。模式集合 `M`：每个值的原文（任意长度 ≥ 1）；长度 ≥ `MASK_MIN` 的值的编码片段（§6.9 的「编码片段」）中长度 ≥ `MASK_MIN` 的；多行值按 CR、LF 切开后长度 ≥ `MASK_MIN` 的行。全部按字节，构造成一个 Aho–Corasick 自动机（最左最长匹配）。
- 处理：输出按字节流读入行缓冲，遇到 `\n` 或 `\r` 时把这一行（不含行界）做替换，每个匹配换成 `[REDACTED]`，再连同行界字节放出；行缓冲超过 `LINE_MAX` 时丢弃这一行的内容，放出 `[输出行超限，已隐藏]` 加行界，直到下一个行界；EOF 时把剩余部分同样处理后放出（不加行界）。
- 放出的字节按 UTF-8 解码进输出环，非法序列换 U+FFFD。
- 遮罩在进入输出环**之前**完成，输出环、CLI、MCP 看到的都只是遮罩后的字节。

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
- 不含授权名、`status`、条目的名字与值（条目改值不影响授权，ADR-020 §3.2）。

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
  - 程序路径不含 `"` `%` `!` `^` `&` `|` `<` `>` `,` `;` `=`、换行与 NUL；**允许空格与括号**（放在引号里，见 §11 第 4 条）。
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

| 对象 | 规则 |
| --- | --- |
| `vault_item_history` | 删 `pinned = 0` 且早于 `HISTORY_KEEP` 的；然后 `pinned = 0` 的 `bytes` 之和仍超过 `HISTORY_BYTES_MAX` 时按 `created_at` 从旧到新删到不超过。删掉的行若被 `vault_own_writes.history_id` 引用，同一事务删那条自有写入记录（ADR-020 §5.7、不承诺 10）。`pinned = 1` 的不删，总量超限时设置页提示 |
| `DELETED` 行（墓碑） | 数量超过 `TOMB_SOFT_MAX` 时，删 `updated_at` 早于 `TOMB_PURGE_AGE` 的，从最旧起，删到不超过或没有可删的为止；没有可删的就全部保留、设置页提示。删除时同一事务删该条目的 `deleted`/`detached` 自有写入记录（r4 评审 R4-P2-01：不因「墓碑已接受」而删）；云端对应的 `v/i/<V>` 由删的这台电脑在提交后删除（尽力） |
| `vault_requests` | `PENDING` 满 `REQUEST_TTL` → `EXPIRED`；终态满 30 天删除 |
| `vault_runs` | 终态且 `dir_state ∈ {NONE, REMOVED}` 满 30 天删除；`REMOVE_FAILED` 重试删除目录 |
| `vault_audit` | 早于 `AUDIT_KEEP` 或超过 20,000 条的最旧部分删除 |
| 云端旧正文 | §6.3 的回收队列，满 `BODY_GC` 删除 |
| 匹配器旧值 | 内存里满 `GUARD_OLD_KEEP` 移除，触发重建 |

### 6.14 使用记录与允许字段

**动作**：`ITEM_CREATE`、`ITEM_UPDATE`、`ITEM_DELETE`、`ITEM_SYNC_ON`、`ITEM_DETACH`、`ITEM_RESYNC`、`ITEM_IMPORT`、`ITEM_EXPORT`、`ITEM_SAVE_FILE`、`ITEM_REVEAL`、`ITEM_COPY`、`GRANT_SAVE`、`GRANT_REVOKE`、`REQUEST_CREATE`、`REQUEST_APPROVE`、`REQUEST_REJECT`、`RUN_CONFIRM_ASKED`、`RUN_CONFIRMED`、`RUN_DENIED`、`RUN_START`、`RUN_END`、`DEVICE_APPROVE`、`DEVICE_JOIN`、`RECOVERY_CREATE`、`RECOVERY_CHANGE`、`RECOVERY_INPUT`、`RECOVERY_JOIN`、`BACKUP_OPEN`、`LK_ROTATE`、`REKEY`、`SYNC_OFF`。`result` = `OK`、`REFUSED:<错误码>` 或 `FAILED:<fail_reason>`。

**允许字段**：密钥库服务产生的错误 `details`、幂等回执、日志行、使用记录，只能含这些类型的值：ID（ULID、`vdid`、`jid`）、条目名、授权名、状态与原因的枚举值、计数与字节数、错误码、时间。实现上全部经过一个只接受这些类型的结构（WI-02），不接受任意字符串；守卫⑤：每个错误分支、每种回执，用含哨兵字符串的输入（值、参数、理由、普通环境变量值）触发，断言输出里没有哨兵。

## 7. 错误码目录

### 7.1 Agent 可见（`domain/src/error.rs`，写法同现有表 `代码 => HTTP, 可重试, fix 种类`）

| 代码 | 定义 | 何时 | `details`（只用 §6.14 的允许字段） |
| --- | --- | --- | --- |
| `SECRET_COMMAND_NOT_GRANTED`（新） | `409, false, Call` | 授权不存在或 §5.2 第 1～4 条不满足 | `reason`：`NONE` / `REVOKED` / `NEEDS_APPROVAL` / `EXPIRED` / `SESSION` / `PENDING`（已有同名申请待批准）；`command`。`NONE` 时 `fix` 是一次可直接执行的 `atm_secret(op:"request", …)`；其余 `fix` 为 `AskUser` |
| `SECRET_COMMAND_INVALID`（新） | `409, false, AskUser` | 程序或解释器不在、扩展名不支持、工作目录不合法、批处理参数不合格 | `reason`：`INVALID_PROGRAM` / `UNSUPPORTED_EXTENSION` / `CWD` / `BATCH_ARG` |
| `SECRET_ITEM_MISSING`（新） | `409, true, Wait` | 绑定的条目不在或已删除（§5.2 第 5 条） | `reason`：`SYNCING`（`fix` 为 `Wait`）/ `DELETED`（`fix` 改为 `AskUser`）；`items`：条目名 |
| `SECRET_RUN_LIMIT`（新） | `429, true, Wait` | 并发达到 `RUN_CONCURRENCY` | `limit` |
| `SECRET_RUN_NOT_FOUND`（新） | `404, false, Reread` | `run_id` 不存在，或不是本会话发起的 | — |
| `SECRET_REQUEST_LIMIT`（新） | `429, false, AskUser` | 本项目待批准申请达到 `REQUEST_PENDING_MAX` | `limit` |
| `SECRET_VALUE_IN_TEXT`（新） | `422, false, Call` | 写入的文字含已知密钥值（§6.9） | `field`、`item`（条目名）；`fix`：把值换成 `vault:<条目名>` |
| `VAULT_UNAVAILABLE`（新） | `503, false, AskUser` | DPAPI 自检失败或 keyring 解不开 | — |
| `PROJECT_PATH_UNBOUND`（新） | `409, false, AskUser` | 运行时项目没有任何绑定路径 | — |
| `INVALID_ARGUMENT` | 现有 | 授权不允许追加参数却给了 `args`；参数超限 | `reason`：`EXTRA_ARGS_NOT_ALLOWED` / `LIMIT` |
| `USER_AUTHORIZATION_REQUIRED` | 现有 | Agent 凭证调 §8.3 的用户路由 | — |

### 7.2 只在界面出现（同一个错误码表，只由 User 路由返回）

| 代码 | 定义 | 何时 |
| --- | --- | --- |
| `VAULT_NAME_TAKEN` | `409, false, AskUser` | 本机已有同名的未删除条目 |
| `VAULT_ITEMS_FULL` | `409, false, AskUser` | 达到 `ITEMS_LOCAL_MAX` |
| `VAULT_ITEM_TOO_LARGE` | `422, false, AskUser` | 超过 `ENV_MAX` / `FILE_MAX` / `NOTE_MAX`，或 `env` 值含 NUL、不是 UTF-8 |
| `VAULT_SYNC_QUOTA` | `409, false, AskUser` | 设为同步会超过 `SYNC_ITEMS_MAX` 或 `SYNC_BYTES_MAX`（`reason`：`ITEMS` / `BYTES`） |
| `VAULT_AUDIT_UNAVAILABLE` | `503, true, Wait` | 使用记录写不进去，拒绝显示、复制、导出、运行 |
| `VAULT_CLIPBOARD_UNAVAILABLE` | `503, true, Wait` | 剪贴板格式设置失败（§6.12） |
| `VAULT_EXPORT_PATH_REFUSED` | `422, false, AskUser` | 导出目标在项目路径之内或已存在 |
| `VAULT_RECOVERY_CODE_INVALID` | `422, false, AskUser` | 恢复码格式或校验位不对 |
| `VAULT_RECOVERY_CODE_MISMATCH` | `422, false, AskUser` | 补输入的恢复码与清单里的恢复公钥不符 |
| `VAULT_RECOVERY_NOT_FOUND` | `404, false, AskUser` | 当前空间里没有这个恢复码能验过的封装 |
| `VAULT_JOIN_EXPIRED` | `409, false, AskUser` | 加入申请超过 `JOIN_TTL` |
| `VAULT_JOIN_CHANGED` | `409, false, AskUser` | 批准时重读的申请与显示时不同（§6.4） |

### 7.3 状态（设置页与托盘；`GET /api/v1/vault/status`，User）

| 状态 | 含义 |
| --- | --- |
| `VAULT_OK` | 正常 |
| `VAULT_OFF` | 未打开密钥库同步（本机部分照常） |
| `VAULT_UNAVAILABLE` | DPAPI 不可用或 keyring 解不开；界面提供「用恢复码打开」 |
| `VAULT_JOIN_PENDING` | 正在等别的电脑批准 |
| `VAULT_REKEYING` | 撤销换空间中（等待新空间的密钥库建好或本机重建） |
| `VAULT_RECOVERY_INPUT_NEEDED` | `rauth_pending = 1`，列出此期间轮换过 LK 或新加入的电脑 |
| `VAULT_GUARD_PARTIAL` | 写入防线只覆盖了部分条目（N / M） |
| `VAULT_GUARD_OFF` | 密钥库不可用，写入防线未生效 |
| `VAULT_HISTORY_PINNED_OVER` | 换钥期间被引用的历史超过 `HISTORY_BYTES_MAX` |
| `VAULT_TOMBS_OVER` | 墓碑超过软上限且没有可清的 |
| `VAULT_RUN_DIRS_LEFT` | 有删不掉的运行临时目录（列出路径） |
| `VAULT_STALE_RECOVERY_CODE` | 有电脑在用已更换的恢复码（在旧纪元写入，被丢弃） |
| `VAULT_INTEGRITY` | 收到同 `vrev` 不同正文等完整性异常（诊断） |

## 8. 接口

### 8.1 MCP `atm_secret`（profile `secrets`）

| 参数 | 类型与上限 |
| --- | --- |
| `op` | `list` / `run` / `status` / `cancel` / `request`；省略时：只有 `command` → `run`，只有 `run_id` → `status`，都没有 → `list` |
| `project` | ≤ 20（同 core） |
| `session` | ≤ 128（同 core） |
| `command` | `GRANT_NAME` |
| `args` | 字符串数组，≤ `EXTRA_ARGS_MAX` 项，每项 ≤ 4,096 字节 |
| `run_id` | ULID |
| `since` | 非负整数（§6.7 输出偏移） |
| `wait_seconds` | 0～`WAIT_MAX`，默认 `WAIT_MAX` |
| `name`、`argv`、`cwd`、`secrets`、`reason` | `request` 用；上限同 §1 与 `vault_requests` |

返回（`structuredContent` 与文本同一份 JSON）：

- `list`：`{commands: [{name, status, items: [条目名]}]}`，`status` 取 §5.2 表的值或 `AVAILABLE`、`CONFIRM_EACH`。
- `run` / `status`：`{state, runId, exitCode?, output, from, next, dropped, truncated}`；`state` 是 §5.4 的状态小写。
- `request`：`{state: "pending_user", requestId}`。
- 输出 schema 在 `OUTPUT_BUDGET`（`native/http/src/output.rs:16`，3,072 字节）之内，入参 schema 在 `PROFILE_BUDGET`（`native/http/src/tools.rs:1013`）之内，WI-05 实测并写进生成文档。

### 8.2 begin 回执提示

`atm_begin` 回执顶层身份字段 `secret_commands`：`{"names": [...], "more": bool, "via": "atm_secret" | "atm secret run <名字>"}`。条件、裁剪与游标合同见 ADR-020 §7.2；`names` 是 `list` 里 `AVAILABLE` 与 `CONFIRM_EACH` 的命令名，按名字排序，取前 `HINT_NAMES_MAX` 个。

### 8.3 REST

| 路由 | 能力 | 主体 |
| --- | --- | --- |
| `GET /api/v1/projects/:code/secret-commands` | `vault.commands_read` | Agent、User |
| `POST /api/v1/projects/:code/secret-runs` | `vault.run` | Agent、User |
| `GET /api/v1/projects/:code/secret-runs/:id?since&wait` | `vault.run` | Agent、User（Agent 只能看自己会话发起的） |
| `POST /api/v1/projects/:code/secret-runs/:id/cancel` | `vault.run` | 同上 |
| `POST /api/v1/projects/:code/secret-requests` | `vault.request` | Agent |
| `/api/v1/vault/*`（条目、授权、申请、使用记录、显示、复制、导入导出、同步、恢复码、状态） | `vault.read` / `vault.reveal` / `vault.write` / `vault.grant` / `vault.sync_configure` | 只经 ui-bridge 的 User；Agent HTTP 上是不读 body 的拒绝桩（`native/http/src/rest.rs:1127` 的写法） |

能力目录的新条目与「用户专属读能力」的枚举修正见 ADR-020 §7.4、WI-02。

### 8.4 CLI（`atm.exe`）

| 退出码 | 含义 |
| --- | --- |
| 0 | 子进程退出码 0（`run`），或命令成功 |
| 1～4 | 照现有（`native/cli/src/main.rs:12-13`） |
| 6 | 子进程非零退出；实际退出码在 stderr 最后一行 `child exit code: <n>` 与 `--json` 的 `childExitCode` |
| 7 | 运行超时 |
| 8 | 运行被取消 |

`atm secret run` 没给 `--session` 时开一个新会话、运行结束时关闭；流式输出按 `since` 增量读，`dropped > 0` 时打印 `[已丢弃 N 字节输出]`；Ctrl+C 发取消并等结果，取消结果未知时打印运行 ID 与「取消结果未知，请用 `atm secret status <ID>` 查看」，退出码 1；连接断开不取消运行。

## 9. 向量

### 9.0 验证方式

下面的值由 **Node 24.14.1** 的 `crypto`（HKDF、HMAC、SHA-256、AES-256-GCM、X25519）算出，再由 **Python 3 + `cryptography` 46.0.7** 独立重算逐项比对：33 项全部一致；§9.9 的编码片段另用 Python `base64`、`urllib.parse` 重算一致。两套都与 Rust 实现无关。脚本在会话临时目录里跑过，用完已删除；WI-00 交付时把输入与期望值写成 §9.11 的 JSON 文件。

与同步规格的交叉核对：用同步规格 §10.3 的测试空间密钥算出的 `names` 是 `17c5d7bf…f82f57df`，与同步规格 §10.3 的值相同。

### 9.1 输入

| 名 | 值 |
| --- | --- |
| 空间密钥 | `00 01 … 1f`（同步规格 §10.3） |
| `spaceId` | `0123456789abcdef01234567`（同步规格 §10.4） |
| VK_0 | `20 21 … 3f` |
| LK（`lk_ver = 1`） | `40 41 … 5f` |
| 电脑 A 身份私钥 / 电脑 B 身份私钥 | `60 61 … 7f` / `80 81 … 9f` |
| 临时私钥 | `a0 a1 … bf` |
| R | `c0 c1 … df` |
| nonce（只用于向量） | `000102030405060708090a0b` |
| 条目 ID | `01JFZ8M2Q4G7R5T6Y8V9W0X1V1` |
| `vrev` | `0194a3b2c1d00001.00000001.000102030405060708090a0b0c0d0e0f` |
| `jid` | `00112233445566778899aabbccddeeff` |
| 值 | `tok_test_0123456789`（UTF-8） |

### 9.2 派生钥与名字

| 项 | 值 |
| --- | --- |
| `names` | `17c5d7bf8a3518b41e04aa3b79e4f05ec097fd0e61065296305ae25ef82f57df` |
| `V`（条目 ID 上） | `e8dcb59974ff21696a13` |
| 同步子钥 salt `lp("atm-vault-sync/v1", spaceId, 0)`（54 字节） | `0000001161746d2d7661756c742d73796e632f7631000000183031323334353637383961626364656630313233343536370000000130` |
| `K_item` | `820c3b1f9aadb0985656e98b93f6ef38495e073fc2da579936e53967c51a8d0c` |
| `K_ptr` | `f0261e047662de1a24afc0d3131c3b29ca687653322798ad8b99af427d0b4f22` |
| `K_meta` | `73e1434745460651bce20d37fef073a6c5631f49c83118b5c36b0809fab39210` |
| `K_local` | `a04c225739c07da0bdd75c1a680702aeb41a9333e24b64b0053a6a8b023d112a` |

### 9.3 AAD（`lp` 编码，hex）

| 用途 | 字节数 | hex |
| --- | --- | --- |
| 指针 | 76 | `0000000b7661756c742d7074722f3100000018303132333435363738396162636465663031323334353637000000013000000018762f692f6538646362353939373466663231363936613133` |
| 清单 | 56 | `0000000c7661756c742d6d6574612f3100000018303132333435363738396162636465663031323334353637000000013000000003762f6d` |
| 正文 | 141 | `0000000c7661756c742d6974656d2f310000001830313233343536373839616263646566303132333435363700000001300000001a30314a465a384d325134473752355436593856395730583156310000003a303139346133623263316430303030312e30303030303030312e3030303130323033303430353036303730383039306130623063306430653066` |
| 本机条目（`lk_ver = 1`，`env`） | 64 | `000000127661756c742d6c6f63616c2d6974656d2f310000001a30314a465a384d32513447375235543659385639573058315631000000013100000003656e76` |

### 9.4 本机条目密文

- 明文：`{"note":"","v":1,"value":"dG9rX3Rlc3RfMDEyMzQ1Njc4OQ"}`
- `cipher`（`ciphertext ‖ tag`）：`5ed0955399e67c559b7be7512611aa7c3aed0c0e7f953ad82ce74ea385d11f6223e12fecd37c498d5ca7358c11d7e7801ee17b7289c453a06acdf67aba00a7e4b8fb1c0f9e2f`

### 9.5 正文、指针、墓碑

| 项 | 值 |
| --- | --- |
| 正文明文 | `{"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","kind":"env","name":"DEPLOY_TOKEN","note":"","v":1,"value":"dG9rX3Rlc3RfMDEyMzQ1Njc4OQ"}` |
| 正文 `ciphertext ‖ tag` | `e14a5d993d9084d4fb68167f2aeefcae8eff8ad336500d3ed104752be2f24fa9a51b5fea11462f8515169b7e36833cbe864ce9c73741143c29bcd4c40bea0c5452d7f865a6a6b24547822e0655d8e1a2aba449c4470a6bfa1bce2940144f17055912f4aadcabefe3c38f80359640880db658da962d0a0ddd0f3364a4602a1e343cb1e260ccd2f661766480` |
| 正文地址 SHA-256(nonce ‖ 上一行) | `d07cdcfd4d681b430980b67affec5127257e7d173ec57d111048ef2dd993c8ed` |
| 指针明文 | `{"b":"d07cdcfd4d681b430980b67affec5127257e7d173ec57d111048ef2dd993c8ed","id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","r":"0194a3b2c1d00001.00000001.000102030405060708090a0b0c0d0e0f","s":"active","v":1}` |
| 指针 `ciphertext ‖ tag` | `4770df0c92ed420c83c8e719e54fee82ccd18621a3305b1fcf9c2dd6ed85a2678c50d457e5bd7feb37807b6b453546f243ca4dab0f0394b1da890c91b8332c7924cfb45a8e75be9cbd4ae2f03b2619e90216abeb81458b94b8e7afe052035e2c7aab9f9bd0a4fc8e39d81e3a7e08cd7d5ecd3cd94740afeea7df6a90ba1153db789080dce895da5f13df690d1a440990a5cc08851bdafd567376296300de74505d306d3a36973fc6e5e9aa36dc36fb5d414294e369ce6c18bea317f5811b0d979fe96a5fc6bf5fd912cd5baffa6c` |
| 墓碑明文（`hlc` +1） | `{"b":null,"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1","r":"0194a3b2c1d00002.00000001.000102030405060708090a0b0c0d0e0f","s":"deleted","v":1}` |
| 墓碑 `ciphertext ‖ tag` | `4770df0c92a15350d887a113e709e0c4cad8fd05cd3b2614a69808d788d19037b00bb75f80ba15ef56d46e23567057ad02cf4bf60a5396e3dcd25893ba6778702fd2e752db21ac80af12a8e2313418e87a60c2e3f847ef90c9e0cae53e053e244da2aa9beba5ce8f7ec45a6a70109c6f55d66cdd1847e9e8f2997682fc0358c435d06759dfc77d79128adb9b7616aa2da2` |

### 9.6 身份、核对码、成员封装

| 项 | 值 |
| --- | --- |
| A 公钥 | `675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f` |
| B 公钥 | `493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d` |
| A 的 `vdid` / B 的 `vdid` | `vd16786d4e5ef744112f1a` / `vd51600d1bad28ef936e05` |
| 核对码（B 申请、A 批准，`level = 1`） | `3ZY6Q-GEKJM-10XED-3H62E-FGDA6R` |
| X25519(A, B) | `fbfb11adeb1d6f71c0571bc1b5dd87519f9a6620b10a5ebc314cbd420c43ba43` |
| 成员封装 AAD（A → B，128 字节） | `000000137661756c742d777261702d6d656d6265722f3100000018303132333435363738396162636465663031323334353637000000013000000020675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f00000020493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531d` |
| `K_wrap` | `03b4bc59da8223e86bfb0598bad9c041e557bf551856c6a24a912e440cfab722` |
| 封装 VK_0 的 `ciphertext ‖ tag` | `20b9a62793bb3dcbb22d5631b0ef656932cc0af52e5b41e29a5eae1dbcaebd08b8f614a675511f871f6d7eb1a9ae1062` |

### 9.7 恢复

| 项 | 值 |
| --- | --- |
| 恢复码 | `atmv1:R30W5-GY4RQ-3CFJ6-9SB5W-SKEES-Z8D3M-PKTKA-XDNYR-V7DDQ-Q6XVV-FKY60` |
| `rsk` | `8916831ca6151615a66df55d4ce1c7c23cf425ed3e47506915fe92bc4b9ce325` |
| `rpk` | `f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b` |
| `K_rauth(0123456789abcdef01234567)` | `3c68ac8c7966befb4adc32855c67867ba00556c582958263e66f0d85651ef23e` |
| `K_rauth(fedcba9876543210fedcba98)`（另一个空间，互不相同） | `b239fed68a12301998d1403f9cdc4cd88129c5bb77ded526c0626cb32a6c9a3c` |
| 临时公钥 | `605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c` |
| X25519(临时, rpk) = X25519(rsk, 临时公钥) | `69724705e22214206d0ca5d90bf93cdfb3174a369af6af1dc164a83be271894d` |
| VK 恢复封装 AAD（`e = 0`、`rv = 1`，138 字节） | `000000187661756c742d777261702d7265636f766572792d766b2f31000000183031323334353637383961626364656630313233343536370000000130000000013100000020605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c00000020f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b` |
| VK 恢复封装 `ciphertext ‖ tag` | `39908c67854e2baaa6986f9fa0e10415b3416203ace3b29599106aac330759c707456cf58e0f7a0be416622ba44c6cb0` |
| VK 恢复封装 `mac` | `a81521b1fe5438712fdf0d8c88fd08ac0969011d526e5ce55f831e673284d767` |
| LK 恢复封装 AAD（A、`lk_ver = 1`、`rv = 1`，164 字节） | `000000187661756c742d777261702d7265636f766572792d6c6b2f310000001830313233343536373839616263646566303132333435363700000016766431363738366434653565663734343131326631610000000131000000013100000020605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c00000020f75df43df7a505823399e13b0865d28b2e99f0c082dab9db9fe0cbe8f2c8cc5b` |
| LK 恢复封装 `ciphertext ‖ tag` | `ade2b25b337d4f480ac3305eb25905d4451e17bd527eda890279396d38d70f35c75257204373b942b67c45d36afa2a61` |
| LK 恢复封装 `mac` | `124d018aad046f43e61bd5d1fcb03b5202c98300ebb8e9535da35ae4924a1afa` |
| 互换：把 VK 恢复封装的密文按 LK 恢复封装的 AAD 与钥匙解 | 认证失败（拒绝） |

WI-11 另加两条拒绝向量（由实现按上面的输入生成、断言失败）：LK 恢复封装换成另一台电脑的 `vdid`；`mac` 用 `K_rauth(fedcba…)` 验。

### 9.8 授权摘要

- `D` 的 JCS：`{"allow_extra_args":0,"argv":["deploy","--prod"],"bindings":[{"as":"env","env":"DEPLOY_TOKEN","item":"01JFZ8M2Q4G7R5T6Y8V9W0X1V1"}],"confirm":0,"cwd":".","env":{"NODE_ENV":"production"},"expires_at":null,"interpreter":"C:\\Windows\\System32\\cmd.exe","program":"C:\\Tools\\deploy.cmd","project":"01JFZ8M2Q4G7R5T6Y8V9W0X1Z0","session":null,"timeout_s":600,"v":1}`（JSON 文本，`\\` 是转义后的一个反斜杠）
- `def_digest`：`3ebb51d5cb04e20a9bdc7ecb0daafef2e12ce65a3e7d2a9115c79c4449b32eb9`

### 9.9 编码片段

值 `sk-t€st/+?é`（UTF-8 14 字节）的 `enc(v)` 加原文，按生成顺序：

| 片段 | 来源 |
| --- | --- |
| `sk-t€st/+?é` | 原文 |
| `c2stdOKCrHN0Lys/w6` | a = 0，标准 |
| `c2stdOKCrHN0Lys_w6` | a = 0，URL 安全 |
| `NrLXTigqxzdC8rP8Op` | a = 1（标准与 URL 安全相同，去重） |
| `zay104oKsc3QvKz/Dq` | a = 2，标准 |
| `zay104oKsc3QvKz_Dq` | a = 2，URL 安全 |
| `736b2d74e282ac73742f2b3fc3a9` | hex 小写 |
| `736B2D74E282AC73742F2B3FC3A9` | hex 大写 |
| `sk-t%E2%82%ACst%2F%2B%3F%C3%A9` | 百分号编码 |

### 9.10 手算

| 项 | 输入 | 期望 |
| --- | --- | --- |
| `vrev` 排序 | `…0001.0000000a.<wid>` 与 `…0001.00000002.<wid>`（hlc 相同） | 前者较大（site 10 > 2） |
| `vrev` 排序 | hlc 与 site 相同，`wid` `00…01` 与 `00…02` | 后者较大 |
| `lp` | `lp("", "0")` | `00000000` `0000000130` |
| 核对码分组 | 26 个字符 | `5-5-5-5-6` |
| 恢复码长度 | 34 字节 | 55 个字符，11 组 |
| 指针合法性 | `s = active, b = null` | 丢弃 |
| 指针合法性 | `s = deleted, b ≠ null` | 丢弃 |
| 接收 | 本机 `vrev = r`，收到相同 `r`、更新的 `e`、正文相同 | 只记新地址 |
| 接收 | 本机 `vrev = r`，收到相同 `r`、正文不同 | 保留本机，`VAULT_INTEGRITY` |
| 重建 | base `active v10`，own `deleted v20`（本机已接受过这条墓碑） | 新空间 `deleted v20`（R4-P2-01） |
| 重建 | base `v10`，own `v20`（已被他人 `v30` 覆盖，历史可得），本机当前 `v30` | 新空间 `v20`，本机 `v30` 进历史 `REKEY` |
| 重建 | base 没有，本机有他人写的 `v15`，own 没有 | 本机这一行进历史 `REKEY` 并删除 |

### 9.11 交付

| 文件（`native/vault/tests/vectors/`） | 内容 | 由哪个 WI 交付并在验收里跑 |
| --- | --- | --- |
| `kdf.json`、`aad.json` | §9.2、§9.3 | WI-01（本机部分）、WI-08（同步部分） |
| `local_item.json` | §9.4 | WI-01 |
| `docs.json` | §9.5 | WI-09 |
| `identity_sas_wrap.json` | §9.6 | WI-08 |
| `recovery.json` | §9.7 与两条拒绝向量 | WI-11 |
| `def_digest.json` | §9.8 | WI-03 |
| `enc.json` | §9.9 | WI-03（遮罩）、WI-04（防线） |
| `cases.json` | §9.10 | 各自的 WI |

## 10. 实现落点

| 内容 | 位置 | WI |
| --- | --- | --- |
| 常量、`lp`、`b32c`、派生、AEAD 包装、文档编解码、`enc(v)`、Aho–Corasick | 新 crate `native/vault`（`atm-vault`） | WI-00 的向量；WI-01、WI-03、WI-04、WI-08 各取所需 |
| DPAPI 显式 entropy | `native/sync/src/dpapi.rs` | WI-01 |
| 迁移 `0003_secrets_vault.sql`、purge、导出与恢复的守卫 | `native/store` | WI-01 |
| 服务（条目、授权、申请、使用记录、清理） | `native/service/src/vault/` | WI-01、WI-02 |
| 运行器 | `native/vault/src/runner.rs`（Windows 部分 `cfg(windows)`） | WI-03 |
| 写入防线接入 | `native/service` 各写入口 | WI-04 |
| MCP、begin 提示、CLI | `native/http`、`native/service/src/read/brief.rs`、`native/cli` | WI-05 |
| 同步：加入、上传、接收、换钥、恢复 | `native/sync` 的连接器旁新模块 `vault.rs` | WI-08～WI-11 |

## 11. ADR 中被本文澄清的地方

| ADR-020 位置 | 原文 | 本文的规则 |
| --- | --- | --- |
| §5.7 重建 | 「新空间 = BV + 保留电脑的自有写入」 | §6.5：保留方以**新空间里已认证的状态**为基准（BV 加上发起方冻结后、其他保留方已补传的写入），再叠自有写入；这些都只能由持新空间钥匙的成员写出。BV 只决定发起方最初写什么 |
| §2.2 表清单 | 9 张表，`vault_items` 有 `sync` 列，`vault_runs` 有 `cleanup_pending` 状态 | §3.1：`sync` 由 `sstate` 表达；另加 `vault_outbox`、`vault_rekey`、`vault_rekey_items`；目录清理是独立的 `dir_state` 列 |
| §5.4 | 没有定义 `vdid`、申请 ID 的格式 | §2.4 |
| §3.2 批处理 | 「程序路径同样不得含这些字符」（含空格） | §6.11：**允许空格与括号**（放在引号里）。`C:\Program Files\nodejs\pnpm.cmd` 是最常见的情形；ADR 担心的参数边界问题来自经 `%*` 转发的参数，程序路径不经转发；`"` `%` `!` `^` `&` `\|` `<` `>` `,` `;` `=` 仍然拒绝 |
| §5.8 恢复码 | 「`atmv1:` + base32 + 校验位」 | §4.8：Crockford base32、2 字节校验、5 个一组；生成时输入最后一组确认已抄下 |
| §5.5 接收 | 只写了 `vrev` 较大才接受 | §6.2 第 5 步：相同 `vrev`、更新纪元的重新加密只记新地址；相同 `vrev`、正文不同按完整性错误 |
| §5.1 范围开关 | 没说关闭密钥库同步时条目怎么办 | §5.5：`SYNCED` 改 `DETACHED`，不写云端，钥匙留在 keyring |
| §5.8 用恢复码打开备份 | 没说打开后同步状态 | §6.6：`sstate = OFF`，`SYNCED` 改 `DETACHED`，要重新加入 |
| §3.7 旧值 24 小时 | 没说存在哪 | §6.9：只在内存，宿主重启后不再有 |
| §5.9 墓碑清理 | 没说云端指针怎么办 | §6.13：清墓碑的电脑提交后删云端指针（尽力） |
| 云端文档的多余字段 | 未定义 | §0、§4.5：拒绝（同步规格是保留在 `x`） |
