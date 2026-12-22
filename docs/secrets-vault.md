# 密钥库规格（vault v1）

> **范围调整（ATM-D-797，2026-12）**：用户决定密钥库只做「本地加密存储 + 加密上云 + 另一端取回解密」。第 II 部分**不按全文实现**，现在的实现是 §12 的最小做法（经电脑同步通道上云，库同步钥由空间密钥派生）；第 II 部分的正文保留，作为以后做成员批准、恢复码、撤销与换钥时的设计依据。运行器（WI-03）冻结为接口；Agent 取用密钥按 §13 的做法（按项目授权一次，ATM-D-805），不用 §6、§8 的按命令授权。

状态：WI-00（ATM-T-1264）**定稿。第 I 部分 r8 APPROVED，第 II 部分 r9 APPROVED（WI-00 共 9 轮评审）**。**第 I 部分因用户决定在 r8 之后做了一处修订，待单项复核**：§6.11 批处理的程序路径允许空格与括号（用户 2026-12-11 拍板，ADR-020 §3.2 同步修改）；分两部分定稿见 §0.1。第 II 部分在 §5.6「模型覆盖范围」表标为覆盖的判定上以可执行模型 `apps/desktop/native/vault/tests/vectors/model.mjs` 为准，其余以正文为准；撤销按用户决定 D-2 = C（2026-12-10，ATM-D-790）。各轮评审与回应（`output/` 下）：r1 `peer-ATM-T-1264-r1.md` / `peer-ATM-T-1264-r1-response.md`；r2 `-r2.md` / `-r2-response.md`；r3 `-r3.md` / `-r3-response.md`；r4 `-r4.md` / `-r4-response.md`；r5 `-r5.md` / `-r5-response.md`；r6 `-r6.md` / `-r6-response.md`；r7 `-r7.md` / `-r7-response.md`；r8 `-r8.md` / `-r8-response.md`；r9 `-r9.md` / `-r9-response.md`（前缀同 r1）。设计依据是 [ADR-020](./adr/ADR-020-secrets-vault.md)（r4 已通过评审）；后续各 WI 照本文写代码、写测试。本文把 ADR 精确到可以实现，**不改变 ADR「已定」里的任何决定**；与 ADR 文字不一致的地方以本文为准，差异列在 §11。

同步相关的编码一律引用 [多台电脑同步协议规格](./multi-device-sync.md)（下称「同步规格」）。**引用固定在 `multi-device` 分支 `0b82875c` 的同步规格定稿**（r8 APPROVED；本轮逐节核对过被引用的条文）；同步规格以后改了被引用的条文，本文跟着改一次版本号，不按「节名不变取最新」浮动。本文不另写一套：HLC 与它的分配公共入口（同步规格 §2.3、§2.3.1）、物理时间（§2.4）、机器号（§2.1）、规范化 JSON 与摘要（§2.6）、文档键前缀 `<D>`（§2.8）、哈希名的算法（§2.9）、密钥与信封 v2（§5.1）、上传与读取（§6.10）、协议等级与按功能抬等级（§6.17、§6.17.1）、换钥流程（§6.15）。本版没有待对齐的点；同步规格再改动被引用的条文时，本文改一次引用版本。

`native/` 指 `apps/desktop/native/`，行号对应本分支 `ayanamislover/secrets-vault`。§9 的向量在仓库里有机器可读文件与独立验证脚本（§9.0）。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「本机条目」指只在这台电脑上的条目；「同步条目」指参与 ADR-020 §5 同步的条目。「成员」指已批准使用同步密钥的电脑。
- 字节串在文中写成小写 hex；`b64url` 是 RFC 4648 §5 的 base64url **不带补位**；`b32c` 见 §2.5。
- 时间：本机库里的时间列沿用现有写法（RFC 3339 UTC 字符串，与 `0001_schema_v1.sql` 一致）；线上的时间是 Unix 毫秒整数；文中「天、小时」按本机单调时钟计算时长。
- JSON：参与摘要或 MAC 的 JSON 一律按同步规格 §2.6 规范化（JCS）；其余 JSON 只要求能被解析。密钥库云端文档里出现不认识的 `v` 或字段时**不接受、也不覆盖**，按 §4.5.1 的版本处理表停下来等升级（与同步规格「保留在 `x`」不同，理由见 §4.5.1）。

### 0.1 两部分定稿

本文分两部分送审、定稿（r7 起）。这只是工作组织方式的调整，不改 ADR-020 的任何决定。

| 部分                                 | 范围                                                                                                                                                                                                                                                                                                                                                                                                                | 是哪些 WI 的依据 |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------- |
| **第 I 部分「本机密钥库」**          | §1、§2.4、§4.1、§4.3 中没有标「II」的行；§2.2、§2.5；§3.1 的阶段 A 迁移与 I6；§3.2 中没有标「II」的段落（启动检查只到 `OFF` 一行）；§3.3；§4.2、§4.4 中没有标「II」的段落；§5.1 的 `LOCAL` 行；§5.2～5.4；§6.1（第 2、5 步与第 4 步的 `vault_sync` 经 E1）；§6.7～6.12；§6.13 中没有标「II」的行；§6.14；§7、§8 中没有标「II」的行；§9.1～9.4 的本机部分、§9.8、§9.9；§9.10 的本机用例；§10 中 WI-01～07、WI-A 的行 | WI-01～07、WI-A  |
| **第 II 部分「密钥库同步与恢复码」** | 其余全部：§2.1、§2.3；§3.1 的阶段 B 迁移与 I1～I5、I7；§3.2 的同步钥匙；§4.5～4.8；§5.1 的同步行与 `apply`；§5.5、§5.6；§6.0、§6.2～6.6；§6.13 的墓碑清理；§7、§8 中标「II」的行；§9 的同步向量与 §9.10 的同步用例；§10 中 WI-08～12 的行；可执行模型 `apps/desktop/native/vault/tests/vectors/model.mjs`。节标题带「（II）」的整节属于第 II 部分                                                                   | WI-08～12        |

**第 I 部分对第 II 部分的全部接触点**。阶段 A 的代码只经下面这些点与同步发生关系；第 I 部分范围内凡是提到阶段 B 的表、列、函数、错误码、接口的地方，都标了「（II）」或写明经哪个接触点（r7 评审 R7-P2-01 后逐条自查过，清单见 `output/peer-ATM-T-1264-r7-response.md`）。第 II 部分以后怎么改，都只改这些点背后的实现和阶段 B 的表，不回改阶段 A 的代码：

| 编号 | 接触点                                                                                                                                        | 阶段 A 的行为                                                                                                                                                             | 第 II 部分接上之后                                                                 |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| E1   | 本机写入事务的同步钩子 `sync_on_write(tx, 改动) -> Result`，在 §6.1 第 2、5 步、同一事务内调用                                                | 空实现：返回 `Ok`，不分配 `vrev`，不写同步表；界面上「同步」不可选                                                                                                        | 按 §5.1 的同步行与 §6.1 第 2、5 步分配 `vrev`、写同步表、生成发件                  |
| E2   | LK 轮换事务钩子 `sync_on_lk_rotate(tx, 旧版本, 新版本)`（§4.4），同一事务内调用                                                               | 空实现                                                                                                                                                                    | 重新加密阶段 B 的密文表（`vault_rekey_items`），重做 LK 的恢复封装                 |
| E3   | 启动检查的额外钥匙 `sync_required_keys()`（§3.2）                                                                                             | 返回空：只检查 `lk_active`                                                                                                                                                | 按 §3.2 的 `sstate` 表返回                                                         |
| E4   | keyring 里 `v`、`lk` 以外的顶层字段（§3.2）                                                                                                   | 读入后原样写回（JSON 值不变），不解释                                                                                                                                     | `id`、`vk`、`rauth` 以及以后的字段都归第 II 部分                                   |
| E5   | 历史清理（§6.13）的两处：`pinned` 是通用的「暂不清理」标记；删除历史行的同一事务里调用 `sync_on_history_delete(tx, 被删的历史行 ID)`          | 清理只删 `pinned = 0` 的行，阶段 A 不置 1；钩子是空实现                                                                                                                   | 撤销换空间期间置 1（§6.5）；钩子删除或改写引用这些行的 `vault_own_writes`（§6.13） |
| E6   | 条目的同步提示 `sync_item_hint(id)`（§5.2 第 5 条）                                                                                           | 返回空：只报 `MISSING_ITEM`                                                                                                                                               | 正文还在下载时报 `SYNCING`                                                         |
| E7   | 预留列与枚举值：`vault_items.mode` 的 `SYNCED`、`DETACHED`，`vault_items.vrev`，历史的 `vrev`、`source_site` 与三种同步原因                   | **第 II 部分定稿前，阶段 A 只建列、不使用**：只写 `mode = LOCAL`、`vrev = NULL`、`source_site = NULL`、原因 `OVERWRITTEN` / `DELETED`，读取时不按这些列分支（WI-01 断言） | 第 II 部分定稿需要别的表示时放进阶段 B 的新表，这些列保持阶段 A 的值               |
| E8   | 错误码、使用记录动作、REST 路由的名字（§7、§8、§6.14）                                                                                        | 只实现第 I 部分的。标「II」的名字保留、不用（路由不注册）                                                                                                                 | 按第 II 部分实现                                                                   |
| E9   | 历史查询的同步元数据 `sync_history_meta(条目 ID 列表) -> {tomb}`（§8.3 `GET /history?deleted=1`）；历史行的 `vrev`、`sourceSite` 直接取预留列 | 返回 `tomb = false`；`vrev`、`sourceSite` 恒为 `null`（E7）                                                                                                               | 按 `vault_sync` 计算 `tomb`                                                        |
| E10  | 历史恢复的同步分支 `sync_restore_target(tx, 条目 ID) -> Option<结果>`（§8.3「历史恢复的结果」），在恢复事务内调用                             | 返回空：只用表中「有 / —」与「无 / 无」两行，结果总是 `LOCAL` 写入                                                                                                        | 按表中有 `vault_sync` 的各行决定同一 ID 还是新 ID、`SYNCED` 还是 `DETACHED`        |
| E11  | 状态接口的同步部分 `sync_status()`（§7.3、§8.3 `GET /status`）与设置页的同步区块                                                              | 返回空：状态数组里只有第 I 部分的项（`VAULT_OK`、`VAULT_UNAVAILABLE`、写入防线与运行目录的项），没有 `gen`                                                                | 加上标「II」的状态项与 `gen`                                                       |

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
| `SYNC_ITEMS_MAX`（II）                    | 500                                  | 同步条目数（`mode = SYNCED`）                                      |
| `SYNC_BYTES_MAX`（II）                    | 33,554,432 字节（32 MiB）            | 同步条目值的字节和                                                 |
| `TOMB_SOFT_MAX`（II）                     | 10,000                               | 没有本机值的同步行（墓碑与脱离标记，§3.1 的 `vault_sync`；软上限） |
| `TOMB_PURGE_AGE`（II）                    | 365 天                               | 超过才清                                                           |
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
| `BODY_GC`（II）                           | 7 天                                 | 云端旧正文回收                                                     |
| `MEMBERS_MAX`（II）                       | 64                                   | 清单 `members`（未撤销的成员）                                     |
| `REVOKED_MAX`（II）                       | 256                                  | 清单 `revoked`；超出时去掉 `at` 最早的                             |
| `CHANGE_CLAIM_TTL`（II）                  | 1 小时                               | 换纪元占位满这个时长后允许用户手动取消（不自动取消，§6.6）         |
| `JOIN_TTL`（II）                          | 30 分钟                              | 加入申请有效期                                                     |
| `HINT_NAMES_MAX`                          | 8                                    | begin 回执提示里的命令名                                           |
| `KEY_BYTES` / `NONCE_BYTES` / `TAG_BYTES` | 32 / 12 / 16                         | §4                                                                 |
| `SAS_BITS`（II）                          | 128                                  | §4.7                                                               |
| `RECOVERY_PREFIX`（II）                   | `atmv1:`                             | §4.8                                                               |

## 2. 标识与编码

### 2.1 引自同步规格的部分（II）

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

### 2.3 版本号 `vrev`（II）

- `vrev = (hlc, site, wid)`，按三元组数值比较；`wid` 是每次写入取的 16 个系统随机字节。
- 编码：`<hlc 16 hex>.<site 8 hex>.<wid 32 hex>`，共 58 个字符，小写，定宽，字符串字典序与数值序相同。
- 不含任何内容摘要（ADR-020 §5.5）。诚实写入下 `vrev` 相同即同一次写入；`vrev` 相同而正文不同按 §6.2 的完整性错误处理。

### 2.4 其他标识

| 标识                                                    | 格式                                                     | 说明                                                         |
| ------------------------------------------------------- | -------------------------------------------------------- | ------------------------------------------------------------ |
| 条目 ID、授权 ID、申请 ID（本机）、运行 ID、使用记录 ID | 26 位 Crockford ULID（与现有 ID 同一生成器）             | 本机库主键                                                   |
| `vdid`（II）                                            | `vd` + hex(SHA-256(身份公钥)) 前 20 位，共 22 个字符     | 电脑的密钥库身份；只由公钥决定                               |
| 加入申请 ID `jid`（II）                                 | 16 个系统随机字节的小写 hex（32 位）                     | `<D>/v/j/<jid>`（§4.5）                                      |
| `V`（条目的文档名）（II）                               | `HMAC-SHA256(names, "vault:" + 条目 ID)` 的 hex 前 20 位 | 与同步规格 §2.9 的 `E` 同一算法、不同前缀                    |
| 正文地址（II）                                          | hex(SHA-256(`nonce ‖ 密文`)) 64 位                       | `<D>/v/c/<地址>`；密文含随机 nonce，所以每次写入的地址都不同 |

### 2.5 `b32c`

Crockford base32 字母表 `0123456789ABCDEFGHJKMNPQRSTVWXYZ`，按字节流从高位起每 5 位一个字符，末尾不足 5 位补 0 位；输出大写、不加补位。解码时先转大写，把 `O` 当 `0`、`I` `L` 当 `1`，去掉 `-` 与空白，然后要求长度正好。

## 3. 数据模型

### 3.1 迁移

分成两个迁移，各属一个阶段（ADR-020 §10：阶段 A 不依赖 ADR-019，可以先发）：

| 迁移                  | 表                                                                                                                                                                                                 | 阶段       |
| --------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- |
| `<n>_vault_local.sql` | `vault_local`、`vault_items`、`vault_item_history`、`vault_grants`、`vault_requests`、`vault_runs`、`vault_audit`                                                                                  | A（WI-01） |
| `<m>_vault_sync.sql`  | `vault_sync`、`vault_devices`、`vault_meta`、`vault_own_writes`、`vault_outbox`、`vault_rekey`、`vault_rekey_items`、`vault_epoch_change`、`vault_approvals`、`vault_body_gc`、`vault_purge_tasks` | B（WI-08） |

- 编号在合入 `main` 时取当时的下一个空号（`store/src/lib.rs:37` 的 `MIGRATIONS` 只能追加，已发布的文本不改）。`<m>` 必须大于同步迁移的号。同步迁移也是合入时取号（同步规格 §3：`NNNN_multi_device_sync.sql`），所以阶段 A 先合入时占 `0002`，不撞号。
- 两个迁移都只建表与索引，不改任何已有表；阶段 B 也不改阶段 A 的表。阶段 A 的表里为第 II 部分预留的列与枚举值（`mode` 的 `SYNCED`、`DETACHED`，`vrev`，历史的 `vrev`、`source_site` 与原因 `DETACHED_LOCAL`、`REKEY`、`RECONCILE`）按 §0.1 的 E7：**第 II 部分定稿前，阶段 A 只建列、不使用**（WI-01 断言阶段 A 的代码只写 `LOCAL`、`NULL`、`OVERWRITTEN`/`DELETED`）。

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
  pinned INTEGER NOT NULL DEFAULT 0,     -- 暂不清理（§0.1 E5）：阶段 A 不置 1；撤销换空间期间被自有写入记录引用的置 1（§6.5）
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
  trust TEXT NOT NULL CHECK (trust IN ('SELF','DIRECT','MANIFEST')),
  approved_by TEXT, via TEXT NOT NULL CHECK (via IN ('ANCHOR','SAS','RECOVERY')),
  joined_at TEXT NOT NULL, revoked_at TEXT
);

-- 单行状态。epoch 是本机在用的纪元：keyring 里有哪几把 VK 不决定在用哪一把（§3.2）。
CREATE TABLE vault_meta (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  sstate TEXT NOT NULL CHECK (sstate IN ('OFF','JOINING','ACTIVE','REKEYING')),
  space_id TEXT, epoch INTEGER, manifest_ver INTEGER NOT NULL DEFAULT 0,
  join_json TEXT,                        -- JOINING 时的加入登记（§6.4）：JCS {via, e, ver, trust, jid, expires_at, rv, rdoc}
  rpk BLOB, rv INTEGER,                  -- 当前恢复公钥与版本
  rauth_pending INTEGER NOT NULL DEFAULT 0, -- 换空间后还没有 K_rauth(S)（§6.6）
  vk_fp TEXT,                            -- 在用 VK 的指纹（§3.2）；JOINING 时是登记的 VK；OFF 时是停用的引用或 NULL（§5.5）
  rauth_fp TEXT,                         -- 在用 K_rauth 的指纹；没有时为 NULL
  lk_rotate_rv INTEGER,                  -- 采用新纪元后待做的 LK 轮换（目标 rv）；做完置 NULL（§6.6）
  recovery_checked_json TEXT,            -- 本机核对过的恢复封装：JCS {space, e, rv, vk_fp, doc}（doc = 那份 v/r 外层明文的 SHA-256 hex，§6.6）
  lk_wrap_json TEXT,                     -- 本机 LK 的恢复封装（§4.6），随整库备份
  sync_space TEXT,                       -- vault_sync 各行属于哪个空间（§6.5「跨空间加入」）；从未同步过为 NULL
  gen INTEGER NOT NULL DEFAULT 0,        -- 每个改变 sstate、join_json、vault_epoch_change、vault_rekey、vault_approvals 或停用引用的事务加一（§6.0.6）
  updated_at TEXT NOT NULL,
  CHECK (sstate IN ('OFF','REKEYING') OR space_id IS NOT NULL),
  CHECK ((sstate = 'JOINING') = (join_json IS NOT NULL)),
  CHECK (sstate <> 'ACTIVE' OR (epoch IS NOT NULL AND vk_fp IS NOT NULL)),
  CHECK (sstate <> 'REKEYING' OR (epoch IS NULL AND vk_fp IS NULL AND rauth_fp IS NULL))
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

-- 撤销换空间（§6.5）。从冻结或切面起，到加入新空间完成（重建）或关闭同步为止。
CREATE TABLE vault_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINER')),
  old_space TEXT NOT NULL,
  new_space TEXT,                        -- 新空间 S'；发起方冻结时还不知道，建新空间时填
  created_at TEXT NOT NULL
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
  step TEXT NOT NULL,                    -- 这一行只在结果未定时存在（§6.6）
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  CHECK ((kind IN ('CREATE','INPUT') AND to_e = from_e AND vk_fp IS NULL AND step = 'PREPARED')
      OR (kind = 'CHANGE' AND to_e > from_e AND vk_fp IS NOT NULL AND step IN ('PREPARED','CLAIMED')))
);

-- 进行中的批准（§6.4「批准」）：写封装之前登记；合并成功、放弃、失效或用户取消时删除；有这一行时本机不发起 CHANGE。
-- 一行只在登记时的上下文里有效（sstate = ACTIVE，space_id、epoch、vk_fp、本机身份都与登记时相同），
-- 失效的行只删除，不改用当前空间或当前身份续做（§6.4「批准登记的生命周期」）。
CREATE TABLE vault_approvals (
  jid TEXT PRIMARY KEY, vdid TEXT NOT NULL, pk BLOB NOT NULL, -- 申请：jid、申请方 vdid 与公钥（用户核对过核对码的那一份）
  space_id TEXT NOT NULL,                -- 批准时的机器空间（vault_meta.space_id）
  e INTEGER NOT NULL,                    -- 封装用的纪元；合并时外层 e 必须还是它
  vk_fp TEXT NOT NULL,                   -- 封装里的 VK_e 的指纹（批准时的 vault_meta.vk_fp）
  approver_vdid TEXT NOT NULL,           -- 批准方身份：本机 vdid
  approver_pk BLOB NOT NULL,             -- 批准方身份：keyring 的 id.pk（核对码里的批准方公钥）
  created_at TEXT NOT NULL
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

**同步状态与本机值的关系**（I1～I5、I7 属于第 II 部分，I6 属于第 I 部分；不变量；WI-01、WI-09 在每个写事务末尾的调试断言与属性测试里检查）：

| 编号 | 不变量                                                                                                                                       |
| ---- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| I1   | `mode = LOCAL` ⇒ 没有 `vault_sync` 行（从未同步过）                                                                                          |
| I2   | `mode = SYNCED` ⇒ `vault_sync.s = active` 且 `vault_sync.vrev = vault_items.vrev`                                                            |
| I3   | `vault_sync.s = deleted` ⇒ 没有 `vault_items` 行（墓碑）                                                                                     |
| I4   | `vault_sync.s = detached` ⇒ 没有 `vault_items` 行（脱离标记；本机没有或已删掉私有副本），或 `mode = DETACHED`（本机保留私有副本）            |
| I5   | `vault_sync.s = active` 而 `mode = DETACHED`：只在密钥库同步不是 `ACTIVE` 时产生（关闭同步，§5.5；或关闭期间恢复历史，§8.3）                 |
| I6   | `vault_items`、`vault_item_history`（以及经 E2 由第 II 部分维护的 `vault_rekey_items`）的全部密文行 `lk_ver = vault_local.lk_active`（§4.4） |
| I7   | `mode = DETACHED` 而没有 `vault_sync` 行：只在跨空间加入之后出现（本机私有副本，旧空间的同步状态已失效，§6.5）                               |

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
  - （II）VK：`vault_meta.vk_fp`；`rauth`：`vault_meta.rauth_fp`。**指纹** `fp(key) = hex(SHA-256(lp("atm-vault-fp/v1", key)))` 的前 32 位（128 位；对 32 字节随机钥匙不泄露可用信息，§9.2 有向量）。按指纹选，所以同一 `(space, rv)` 下即使暂时有两把不同的钥匙（一把是被放弃的准备钥匙），也不会选错。
  - （II）进行中的恢复码操作准备的钥匙：`vault_epoch_change.vk_fp`、`rauth_fp`。
  - （II）加入途中（含撤销发起方建新空间）登记的钥匙就是 `vault_meta.vk_fp`、`rauth_fp`（`JOINING`，§6.4）。
- `lk`：保留全部版本（同一台电脑恢复旧备份要用旧 LK）。新版本号 = keyring 里已有的最大 `ver` + 1（未激活的也算，版本号永不复用）。
- （II）`id`：密钥库身份，打开同步时生成；没打开过、或用恢复码打开备份之后为 `null`。
- （II）`vk`、`rauth`：**保留集合** = 被 `vault_meta`、`vault_epoch_change` 两处任一指纹引用的。宿主启动时（库打开之后）删除不在保留集合里的 `vk`、`rauth`；激活、放弃、清掉停用引用（§5.5）的事务提交后也立即删。保留集合（钥匙留不留）与下面的启动检查（缺了算不算不可用）是两条独立的规则。
- （II）**登记先于发布**：任何流程在把一把新 VK 或 `K_rauth` 用到云端文档里（加密、封装、MAC、写进清单）之前，必须先在一个写事务里把它的指纹登记进上面两处之一；登记之后重试一律沿用，直到这个流程提交（指纹转到 `vault_meta`）或确认放弃。没登记就崩溃的钥匙从未被用过，启动时删除无害。各流程的登记点：建锚（含撤销发起方建新空间）、加入、用恢复码加入记 `vault_meta.vk_fp`/`rauth_fp`（`JOINING` 期间，`join_json.via` 区分，§6.4、§6.5、§6.6）；首次生成、补输入、更换恢复码记 `vault_epoch_change`（`kind` 区分，§6.6）。
- 写入：写 `keyring.dpapi.<pid>.tmp`，`FlushFileBuffers`，再 `MoveFileExW(…, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`；目录与文件设仅当前用户 + SYSTEM 的受保护 ACL（`D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;<用户 SID>)`，目录带继承标志，文件不带）。
- 打开时自检：对 16 个随机字节做一次 protect→unprotect 往返，且密文里不含这 16 个字节；失败 → 整个密钥库 `VAULT_UNAVAILABLE`。文件存在但解不开（换了 Windows 用户或电脑）→ 同样不可用，界面提示「用恢复码打开」（§6.6）。打开时还按 `vault_meta.sstate` 检查被引用的钥匙都在 keyring 里（第 I 部分只有 `OFF` 一行；其余经 §0.1 E3），缺任何一把 → `VAULT_UNAVAILABLE`（诊断写明缺哪一类，不写钥匙）：

  | `sstate`                        | 必须在 keyring 里                                                                                            |
  | ------------------------------- | ------------------------------------------------------------------------------------------------------------ |
  | `OFF`（含没有 `vault_meta` 行） | `lk_active`                                                                                                  |
  | `JOINING`（II）                 | `lk_active`、`id`；`vk_fp`、`rauth_fp` 非空时它们指向的钥匙                                                  |
  | `REKEYING`（II）                | `lk_active`、`id`                                                                                            |
  | `ACTIVE`（II）                  | `lk_active`、`id`、`vk_fp` 指向的 VK；`rauth_fp` 非空时它指向的 `K_rauth`；`vault_epoch_change` 里登记的钥匙 |

- **与库的一致性**（两步：落盘、激活）：
  1. 落盘：新钥匙先写进 keyring（上面的原子替换），此时库还不引用它。
  2. 激活：一个库事务把引用改成新钥匙（`lk_active`；第 II 部分的 `epoch` 与 `vk_fp`、`rv` 与 `rauth_fp`），LK 的激活还要在同一事务里把用旧钥匙的密文全部换掉（§4.4）。
  - 第 2 步失败或崩溃：库仍引用旧钥匙，keyring 里多出一把未被引用的。**LK**：同一个操作重试时生成新钥匙（版本号再加一），不沿用那一把（LK 从不离开本机，换一把没有代价）。**VK 与 `K_rauth`**（II）：只要已经登记进上面两处之一，就可能已经发布出去（成员封装、恢复封装、清单的 `rauth`、用它加密的清单），**不得**换新的；重试一律沿用登记的那一把，直到按 §6.0 的判定这次操作提交或放弃。没登记进去就崩溃的，启动时当作没被引用删除。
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

| 钥                                           | 输入                       | salt                                  | info                            |
| -------------------------------------------- | -------------------------- | ------------------------------------- | ------------------------------- |
| 本机条目钥 `K_local`                         | LK                         | `atm-vault-local/v1`                  | `item`                          |
| 同步子钥 `K_item` / `K_ptr` / `K_meta`（II） | VK_e                       | `lp("atm-vault-sync/v1", spaceId, e)` | `item` / `ptr` / `meta`         |
| 封装钥 `K_wrap`（II）                        | X25519 共享秘密（32 字节） | `atm-vault-wrap/v1`                   | 该封装的 AAD 字节（§4.3）       |
| 恢复私钥 `rsk`（II）                         | R（32 字节）               | `atm-vault-recovery/v1`               | `x25519`                        |
| 恢复认证钥 `K_rauth(S)`（II）                | R                          | `atm-vault-rauth/v1`                  | spaceId `S`（24 位 hex 字符串） |

- LK、VK、身份私钥、R、`wid`、`jid`、nonce、临时私钥：一律取系统随机源（同 `sync-protocol/src/crypto.rs` 的 `random_bytes`），取不到就拒绝这次操作，不退回别的来源。
- X25519 私钥按 RFC 7748 使用（钳位由 X25519 函数完成，存的是原始 32 字节）。共享秘密全零（对方给的是低阶点）→ 拒绝。
- （II）`names` 钥按同步规格 §5.1 由空间密钥派生，只用来算 `V`（§2.4）。

### 4.2 AEAD

- AES-256-GCM，nonce 12 字节（系统随机，每次加密新取），tag 16 字节。
- **密封值** `sealed = nonce ‖ ciphertext ‖ tag`。库里拆成 `nonce` 与 `cipher`（= `ciphertext ‖ tag`）两列；线上 JSON 用 `n` = b64url(nonce)、`c` = b64url(ciphertext ‖ tag)。
- 解密先取 AAD（§4.3，全部字段解密前可得）。同步文档（II）认证失败按 §6.0 记为 `Unknown(CORRUPT)`（不是「没有这份文档」）：不改本机任何状态，不报给 Agent，只记诊断。

### 4.3 AAD 与 MAC 的字节编码

都是 `lp(…)`（§2.2）。第一个字段是标签，标签里带格式版本。

| 用途                | 字段（按顺序）                                                                    | 解密前从哪来                             |
| ------------------- | --------------------------------------------------------------------------------- | ---------------------------------------- |
| 本机条目            | `"vault-local-item/1"`, 条目 ID, `lk_ver`, `kind`                                 | 库里同一行                               |
| 指针（II）          | `"vault-ptr/1"`, spaceId, e, `"v/i/" + V`                                         | 文档键与外层明文的 `e`                   |
| 清单（II）          | `"vault-meta/1"`, spaceId, e, `"v/m"`                                             | 同上                                     |
| 正文（II）          | `"vault-item/1"`, spaceId, e, 条目 ID, `vrev`                                     | 条目 ID 与 `vrev` 取自**已认证**的指针   |
| 成员封装（II）      | `"vault-wrap-member/1"`, spaceId, e, 发送方公钥, 接收方公钥                       | 发送方公钥在封装文档明文里；接收方是自己 |
| VK 的恢复封装（II） | `"vault-wrap-recovery-vk/1"`, spaceId, e, `rv`, 临时公钥, 恢复公钥                | 封装文档明文里                           |
| LK 的恢复封装（II） | `"vault-wrap-recovery-lk/1"`, spaceId, `vdid`, `lk_ver`, `rv`, 临时公钥, 恢复公钥 | `vault_meta.lk_wrap_json` 明文里         |

**恢复 MAC**（II）：`mac = HMAC-SHA256(K_rauth(S), lp("vault-rmac/1", AAD, nonce ‖ ciphertext ‖ tag))`，hex 64 位。VK 与 LK 的恢复封装都带；`S` 就是 AAD 里的 spaceId。验证用常量时间比较，**先验 MAC 再解封装**。

封装（三种，II）的明文是 32 字节原始钥匙，AEAD 钥 = `K_wrap`（HKDF info 就是这一行的 AAD 字节），AEAD 的 AAD 也是同一串字节。所以 `key_kind`（`vk` / `lk`）、空间、纪元或电脑与 `lk_ver` 同时绑在钥匙派生、AEAD 与 MAC 上，互换任何一项都解不开或验不过（§9.6 有互换向量）。

### 4.4 本机条目密文

- 明文 = JCS `{"note": 备注, "v": 1, "value": b64url(值字节)}`。
- `vault_items.nonce`、`cipher` = §4.2；钥 `K_local(lk_active)`；AAD = §4.3「本机条目」。
- 历史行（`vault_item_history`）与快照行（`vault_rekey_items`，II，经 E2 维护）用同一格式、同一 AAD（条目 ID 是原条目的 ID）。
- **轮换 LK**（§3.2 的两步）：先把新版本落盘进 keyring；然后一个写事务：`vault_items`、`vault_item_history` 的全部行用新版本重新加密、`lk_ver` 改成新版本，`vault_local.lk_active` 改成新版本，同一事务内调用 E2（第 II 部分在这里重新加密 `vault_rekey_items`、按 §6.6 的条件重做 `lk_wrap_json`）；提交。超出写入预算或失败 → 整体回滚，库仍全部是旧版本。
- **备份一致性**（`lk_wrap_json` 与「用恢复码打开备份」两句属于第 II 部分）：由 §3.1 的 I6，任何已提交的库状态（所以任何整库备份，`store/src/backup.rs:488` 的 `VACUUM INTO`）里的密文只用一把 LK，就是那份备份里的 `lk_active`。`lk_wrap_json` 封装的是同一把（`lk_ver = lk_active`），以下情形除外，设置页如实提示：没生成过恢复码（`lk_wrap_json` 为空）；`rauth_pending = 1` 期间轮换过 LK（保留的是旧版本的封装，ADR-020 §5.7 已接受的降级）。用恢复码打开备份（§6.6）先核对 `lk_wrap_json.lk_ver = lk_active`，不等 → `VAULT_RECOVERY_NOT_FOUND`（这份备份不能用恢复码打开）。

### 4.5 云端文档（II）

全部在 `<D>/v/` 下，外层是同步规格 §5.1 的信封 v2。下表是**外层明文**（一律 JCS）。字段全部必需；遇到不认识的 `v`、`k` 或字段按 §4.5.1 处理。

| 键               | 写法               | 外层明文                                               | 内层明文（AEAD 之后） |
| ---------------- | ------------------ | ------------------------------------------------------ | --------------------- |
| `v/m`            | 可变，按修订号 CAS | `{"c","e","k":"vm","n","v":1}`                         | 清单，见下            |
| `v/j/<jid>`      | CAS 0              | `{"at","jid","k":"vj","name","pk","v":1,"vdid"}`       | —                     |
| `v/w/<e>/<vdid>` | CAS 0              | `{"c","e","fpk","from","jid","k":"vw","n","to","v":1}` | 32 字节 VK_e          |
| `v/r/<e>.<rv>`   | CAS 0              | `{"c","e","epk","k":"vr","mac","n","rpk","rv","v":1}`  | 32 字节 VK_e          |
| `v/i/<V>`        | 可变，按修订号 CAS | `{"c","e","k":"vi","n","v":1}`                         | 指针，见下            |
| `v/c/<地址>`     | CAS 0              | `{"c","e","k":"vc","n","v":1}`                         | 正文，见下            |

- `pk`、`fpk`、`epk`、`rpk` 是 b64url 的 32 字节公钥；`at` 是 Unix 毫秒；`name` ≤ 64 个字符（电脑名）；`from`、`to`、`vdid` 是 §2.4 的 `vdid`，读取方必须核对 `vdid` 与对应公钥相符：比较完整公钥，同一 `vdid` 而公钥不同 → 拒绝这份文档，不覆盖 `vault_devices`。
- `v/w` 的 `jid`：批准时是那条申请的 `jid`；换纪元（§6.6）写的封装为 `null`。外层字段，不参与认证，只让申请方挑出本次申请的封装（§6.4「批准」）。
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
      "name": "台式机",
      "by": null,
      "via": "anchor",
      "at": 1765400000000
    },
    {
      "id": "vd…",
      "pk": "<b64url>",
      "name": "笔记本",
      "by": "vd…",
      "via": "sas",
      "at": 1765400100000
    }
  ],
  "revoked": [{ "id": "vd…", "pk": "<b64url>", "at": 1765500000000 }],
  "rpk": "<b64url> | null",
  "rv": 1,
  "rauth": "<b64url 32 字节> | null",
  "next": null
}
```

- `members` 按 `id` 排序，最多 `MEMBERS_MAX`；`via` ∈ `anchor` / `sas` / `recovery`；`by` 是批准者 `vdid`（锚与恢复码加入为 `null`）。
- `revoked`：被撤销电脑的 `{id, pk, at}`（`at` = 撤销时间），按 `id` 排序，最多 `REVOKED_MAX`，超出时去掉 `at` 最早的；同一 `id` 只出现一次。`members` 与 `revoked` 的 `id` 不得相交。
- `rauth` 是当前空间、当前恢复码的 `K_rauth(S)`（§6.6），换空间后用户补输入恢复码之前为 `null`；`rpk` 与 `rv` 是当前恢复公钥与版本，没有恢复码时 `rpk = null`、`rv = 0`。
- `ehi`：这个空间里**被占用过的最大纪元号**（§6.6 的占位会把它加一，取消了也不回退）；`ehi ≥` 外层 `e`。
- `next`：进行中的换纪元占位，`null` 或 `{"at", "by", "cid", "e", "rv"}`（`by` 是发起者 `vdid`，`cid` 32 hex，`e` 是目标纪元，`rv` 是目标恢复版本），§6.6。
- **大小**：上限按**最终序列化后的外层明文字节数**判断（同步规格 §5.1「大小按最终序列化后的完整明文判断」）。生成文档的函数在写进 `vault_outbox` 之前量一次实际字节数：`v/c/` ≤ `OBJECT_MAX_PLAINTEXT`，其余 ≤ `MUTABLE_MAX_PLAINTEXT`，超过就拒绝这次写入（`VAULT_ITEM_TOO_LARGE`；清单超限是实现错误，`INTERNAL_ERROR`）。参考量级（不作为判断依据）：2 MiB 的值经正文与外层两层 b64url，外层明文约 3.73 MiB；指针外层约 400 字节；64 个成员加 256 条撤销记录的清单约 60 KB。
- **列举**：恢复时列 `v/r/<e>.` 下的文档，传给中继 `prefix` 参数的是字面前缀 `<D>/v/r/<e>.`（`sync/src/relay.rs` 的 `list_documents` 处理分页）；文中的 `v/r/<e>.*` 只是通配写法。

#### 4.5.1 字段取值与版本处理（II）

| 字段              | 取值                                                                                           |
| ----------------- | ---------------------------------------------------------------------------------------------- |
| `v`（外层与内层） | 本版只有 `1`                                                                                   |
| `e`               | 0 ～ 2³¹−1 的整数；在文档键里写十进制、无前导零                                                |
| `rv`              | 0 ～ 2³¹−1；`v/r/` 的键与外层 `rv` 必须相同，且 ≥ 1                                            |
| `ver`             | 1 ～ 2⁵³−1                                                                                     |
| `ehi`             | `e` ～ 2³¹−1                                                                                   |
| `level`           | 本版只有 `1`（密钥库格式等级，`VAULT_FORMAT`；与同步名册的协议等级是两回事）                   |
| `at`              | 0 ～ 2⁴⁸−1                                                                                     |
| `n` / `c`         | b64url，解码后 12 字节 / ≥ 16 字节                                                             |
| `mac`             | 64 位小写 hex                                                                                  |
| `cid`             | 32 位小写 hex                                                                                  |
| `jid`             | 32 位小写 hex；`v/w` 的外层 `jid` 另可为 `null`（换纪元写的封装，§4.5），其余文档不可为 `null` |

读到的文档不合上表或 §4.5，按下表分三类处理。**任何一类都不改本机状态，也不成为覆盖云端的理由**（§6.3）：

| 类         | 判定                                                                                                     | 处理                                                                                                                                                                 |
| ---------- | -------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **不兼容** | 外层或内层 `v` 不是 1；`k` 不认识；认证通过的内层里有不认识的字段                                        | `Unknown(UPGRADE)`（§6.0）。可变文档（`v/m`）→ 停止密钥库同步，状态 `VAULT_UPGRADE_NEEDED`；指针 → 这个条目暂停上传与接收，状态同上；不可变文档 → 不使用。升级后重读 |
| **缺钥**   | 外层合法，`e` 不是本机在用纪元                                                                           | `e` 大于在用纪元 → 经受信封装取钥（§6.0.2），取到前是 `Unknown(NO_KEY)`，并触发 §6.6「采用新纪元」；小于 → 旧纪元，只用于 §6.0.4 第 4 条的旧纪元替换                 |
| **损坏**   | 外层 `v = 1` 却缺字段、多字段或取值越界；`e` 是在用纪元但 AEAD 认证失败；内层取值越界；`vdid` 与公钥不符 | `Unknown(CORRUPT)`（不是「不存在」），记诊断 `VAULT_INTEGRITY`；指针的修复只能由用户触发（§6.3）                                                                     |

理由：密钥库文档只能由持当前纪元 VK 的成员写出，合法的新版本写入方一定会改 `v`。所以同一 `v` 下的多余字段不是「要保留的扩展」，而是损坏或版本错配；但它也不能当成覆盖依据（合法的新版本可能加字段），所以一律停下来等升级或用户确认，不自动处理。协议等级见 §5.5「同步等级」。

### 4.6 封装（II）

| 封装          | 发送方私钥               | 接收方公钥     | 存在哪                              |
| ------------- | ------------------------ | -------------- | ----------------------------------- |
| 成员封装      | 发送方的身份私钥（静态） | 接收方身份公钥 | `v/w/<e>/<vdid>`                    |
| VK 的恢复封装 | 每次新取的临时私钥       | 恢复公钥       | `v/r/<e>.<rv>`，带 `mac`            |
| LK 的恢复封装 | 每次新取的临时私钥       | 恢复公钥       | `vault_meta.lk_wrap_json`，带 `mac` |

`lk_wrap_json` = JCS `{"c","epk","k":"lr","lk_ver","mac","n","rpk","rv","space","v":1,"vdid"}`。接收方解开成员封装时，只认判定上下文 `ctx.T`（§6.0.1）：各状态只负责构造 `T`，校验规则只有这一处。`fpk` 必须满足下面之一，否则拒绝这份封装：

- `fpk` 与 `T` 中某一行的完整公钥逐字节相同，且 `from` 等于那一行的电脑 ID。`T` 的每一行都是 `{id, pk}`：在 `ACTIVE` 与「`OFF` 有停用引用」时取 `vault_devices` 中未撤销的行（`id` = 它的 `vdid`），在 `JOINING` 时就是 `join_json.trust` 的行（核对码加入是批准方，恢复码加入是用户确认过的清单成员，建锚为空）；
- **自封装**：`fpk` 与 keyring 里本机身份公钥 `id.pk` 逐字节相同，且 `from` 等于本机 `vdid`。只在一种情形出现：换纪元的发起方读到自己写的 `v/w/<t>/<自己>`（例如重置 `recovery_op` 之后，§6.0.6）。发起方采用自己发起的纪元时**不依赖**这份封装：直接用 `vault_epoch_change.vk_fp` 指向的准备钥匙，读到自封装时只核对解出的钥匙与准备钥匙相同（§6.6）。

### 4.7 核对码（II）

```text
sas = b32c( SHA-256( lp("atm-vault-sas/v1", level, spaceId, jid, 申请方公钥, 批准方公钥) )[0..16] )
```

16 字节 = 128 位，`b32c` 得 26 个字符，显示成 `5-5-5-5-6` 分组（例 `3ZY6Q-GEKJM-10XED-3H62E-FGDA6R`）。两边各自用自己算的结果显示，用户核对的是整串。

### 4.8 恢复码（II）

```text
R = 32 个系统随机字节
check = SHA-256("atmv1" ‖ R)[0..2]
恢复码 = "atmv1:" + 每 5 个字符一组用 "-" 连接( b32c(R ‖ check) )
```

`R ‖ check` 是 34 字节 = 272 位，`b32c` 得 55 个字符（最后一个字符的低 3 位是补的 0），11 组。解析：去掉前缀，按 §2.5 解码成 34 字节，核对 `check`，不符 → `VAULT_RECOVERY_CODE_INVALID`（只说「恢复码有误，请检查」，不说哪一位）。

## 5. 状态机

### 5.1 条目

条目的状态由两张表合起来表示（§3.1 的不变量 I1～I6）。下文的状态名：

| 状态             | `vault_items`                                                            | `vault_sync`                                                                            |
| ---------------- | ------------------------------------------------------------------------ | --------------------------------------------------------------------------------------- |
| `LOCAL`          | `mode = LOCAL`                                                           | 无                                                                                      |
| `SYNCED`（II）   | `mode = SYNCED`，`vrev = r`                                              | `(r, active)`                                                                           |
| `DETACHED`（II） | `mode = DETACHED`；`vrev` 非空 = 未改过的那一版，`NULL` = 脱离后本机改过 | `(r, detached)`；或关闭同步之后的 `(r, active)`（I5）；或跨空间加入之后没有这一行（I7） |
| `TOMB`（II）     | 无                                                                       | `(r, deleted)` 或 `(r, detached)`：墓碑、脱离标记（本机没有或已删掉私有副本）           |
| 无               | 无                                                                       | 无                                                                                      |

**本机写入**（§6.1；标「II」的行经 E1，「新 `vrev`」= `sync::tx_hlc` 分配，§2.1）：

| 从               | 事件                 | 到                                     | 同时做                                                                                                |
| ---------------- | -------------------- | -------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| 无               | 新建，不同步         | `LOCAL`                                | —                                                                                                     |
| 无（II）         | 新建，勾选同步       | `SYNCED`                               | 新 `vrev`；自有写入记录；上传                                                                         |
| `LOCAL`          | 改值 / 改名 / 改备注 | `LOCAL`                                | 旧值进历史 `OVERWRITTEN`                                                                              |
| `LOCAL`（II）    | 勾选同步             | `SYNCED`                               | 新 `vrev`；自有写入记录；上传                                                                         |
| `LOCAL`          | 删除                 | 无                                     | 值进历史 `DELETED`                                                                                    |
| `SYNCED`（II）   | 本机改               | `SYNCED`                               | 新 `vrev`；旧值进历史（带旧 `vrev`）；自有写入记录；上传                                              |
| `SYNCED`（II）   | 本机删除             | `TOMB`（`deleted`）                    | 新 `vrev`；值进历史 `DELETED`；删 `vault_items` 行；自有写入记录；上传 `deleted` 指针                 |
| `SYNCED`（II）   | 本机停止同步         | `DETACHED`                             | 新 `vrev`；`vault_sync = (新, detached)`；`vault_items.vrev` 不变；自有写入记录；上传 `detached` 指针 |
| `DETACHED`（II） | 本机改               | `DETACHED`                             | 旧值进历史；`vault_items.vrev = NULL`；不上传，不改 `vault_sync`                                      |
| `DETACHED`（II） | 本机「重新同步」     | `SYNCED`                               | 新 `vrev`；当前值作为 `active` 上传；自有写入记录                                                     |
| `DETACHED`（II） | 本机删除             | `TOMB` 或（I5 时）只剩 `vault_sync` 行 | 值进历史 `DELETED`；删 `vault_items` 行；不上传，不改 `vault_sync`                                    |

**接受一个远端状态**（II）`apply(id, r, s, 正文)`：接收（§6.2 第 7 步）用这个函数，前提是 `r` 大于本机 `vault_sync.vrev`（没有这一行视为 −∞），正文已按 §6.2 认证（`s = active` 时）。保留方重建（§6.5）**不用** `apply`，用 §6.5 的 `reset`：它不要求版本增大，允许回退到新空间的基准（r7 评审 R7-P1-01）；单个条目的本机效果（换值、进历史、提示）仍照下表各格。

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

| 序  | 条件                                                  | 不满足时的 `status` / 错误 `reason`                                                                                                     |
| --- | ----------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | `status = ACTIVE`                                     | `REVOKED`                                                                                                                               |
| 2   | `approved_digest = def_digest`                        | `NEEDS_APPROVAL`                                                                                                                        |
| 3   | `expires_at` 为空或晚于现在                           | `EXPIRED`                                                                                                                               |
| 4   | `session_id` 为空，或等于发起会话且会话未关闭         | `SESSION`                                                                                                                               |
| 5   | 每个绑定的条目有 `vault_items` 行                     | `MISSING_ITEM`（经 E6：`vault_sync` 是 `active`、或已认证的较新 `active` 指针的正文还在下载时为 `SYNCING`；阶段 A 只有 `MISSING_ITEM`） |
| 6   | `program`（以及 `interpreter`）文件存在               | `INVALID_PROGRAM`                                                                                                                       |
| 7   | 密钥库可用                                            | `VAULT_UNAVAILABLE`                                                                                                                     |
| 8   | 项目不在回收站（`projects.lifecycle` 不是 `TRASHED`） | `PROJECT_TRASHED`（错误码用现有的 `PROJECT_LIFECYCLE_CONFLICT`，`domain/src/error.rs:118`；§3.3：永久删除前不会再有新运行）             |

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

### 5.5 密钥库同步（`vault_meta.sstate`）（II）

四个状态。`JOINING`、`REKEYING` 和「`OFF` 且有停用引用」都可能长时间停留，每个都有用户出口（§6.0.6）。完整的状态机、事件与不变量见 §5.6。

| 从                  | 事件                                                     | 到                                                         |
| ------------------- | -------------------------------------------------------- | ---------------------------------------------------------- |
| `OFF`（无停用引用） | 打开同步，空间里还没有 `v/m`                             | `JOINING`（`ANCHOR`，§6.4）                                |
| `OFF`（无停用引用） | 「使用同步的密钥」或「用恢复码加入」                     | `JOINING`（`SAS` / `RECOVERY`，§6.4、§6.6）                |
| `OFF`（有停用引用） | 重新打开同步，判定成功（见下）                           | `ACTIVE`                                                   |
| `JOINING`           | 加入完成（§6.4）                                         | `ACTIVE`（有 `vault_rekey` 行时在同一事务里重建，§6.5）    |
| `JOINING`           | 申请满 `JOIN_TTL`（还没收到封装）、用户取消、重置 `join` | 进入前的状态：有 `vault_rekey` 行回 `REKEYING`，否则 `OFF` |
| `ACTIVE`            | 撤销：冻结（发起方）或切面（保留方），§6.5               | `REKEYING`                                                 |
| `REKEYING`          | 发起方建新空间；保留方的用户「加入新空间」               | `JOINING`                                                  |
| `REKEYING`          | 用户关闭同步                                             | `OFF`（无停用引用，见下）                                  |
| `ACTIVE`            | 用户关闭同步                                             | `OFF`（有停用引用，见下）                                  |
| `ACTIVE`            | 采用新纪元（§6.6）                                       | `ACTIVE`                                                   |

`vault_meta.gen` 在每个改变 `sstate`、`join_json`、`vault_epoch_change`、`vault_rekey`、`vault_approvals` 或停用引用的事务里加一；用户重置凭它绑定到具体的一次操作（§6.0.6）。

**关闭同步**（USER）。`ACTIVE` 时：有 `vault_epoch_change` 行或 `lk_rotate_rv` 非空 → 拒绝（`VAULT_RECOVERY_CHANGE_BUSY`；要先等它做完，或先重置 `recovery_op`）。否则一个写事务：

- 全部 `SYNCED` 条目改 `DETACHED`（`vault_items.vrev` 不变），`vault_sync` 不动（I5；以后重新打开时仍是回放防线）；
- `vault_meta.sstate = OFF`；**`space_id`、`epoch`、`vk_fp`、`rauth_fp`、`rpk`、`rv`、`manifest_ver` 保留**，作为「停用的同步引用」；`lk_wrap_json`、`sync_space` 保留；
- `vault_outbox` 里 `PENDING` 的改 `VOID`；`vault_approvals` 全部删除（进行中的批准取消；已写的封装留作遗留封装，§6.4）；`vault_devices`、`vault_own_writes` 保留；`gen + 1`；
- 不写云端。

`REKEYING` 时（这是撤销期间的用户出口）：一个写事务。`SYNCED` 条目改 `DETACHED`；删除 `vault_rekey`、`vault_rekey_items`（`vault_approvals` 已在停用旧空间时清空，§6.5）；`pinned` 归零；发件表 `PENDING` 的改 `VOID`；`sstate = OFF`，**不留停用引用**（旧空间已停用，§6.5）；`gen + 1`。以后再加入任何空间都走 §6.5「跨空间加入」。

钥匙随之保留：保留集合按指纹看引用，不看 `sstate`（§3.2），所以停用引用指着的 VK 与 `K_rauth` 不会被启动回收删掉；启动检查在 `OFF` 时只要求 LK，停用引用指着的钥匙缺了也不算不可用。

**重新打开同步**（USER，`OFF` 且有停用引用）：`sync::require_level(2)`；然后 `observe(v/m)`，`ctx` 取 §6.0.1 的 `OFF` 行（高水位就是停用引用）。验证期间停用引用与钥匙一律保留，`sstate` 仍是 `OFF`：

| 情形                                                                                                                       | 依据                                                                                               | 处理                                                                                                                                                |
| -------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| 停用引用的 `space_id` 不是本机当前的机器空间，或 keyring 里没有 `vk_fp`（`rauth_fp` 非空时也包括它）指向的钥匙，或没有身份 | 本机事实：引用已失效                                                                               | 一个写事务清掉停用引用（之后按保留集合删钥匙），走 §6.4 的加入                                                                                      |
| `CURRENT`，本机 `vdid` 在 `members` 里                                                                                     | 已认证、不比停用的旧                                                                               | 核对 §3.2 的 `ACTIVE` 钥匙齐全；一个写事务：`sstate = ACTIVE`，按接收清单吸收这份清单（`rauth` 与停用的不同 → 先落盘）；之后拉取全部 `v/i/`（§6.2） |
| `ADVANCED`（受信封装来自保留的 `vault_devices`），本机在 `members` 里                                                      | 已认证                                                                                             | VK_e 落盘；一个写事务同时完成恢复与 §6.6「采用新纪元」第 b 步；之后同上                                                                             |
| `CURRENT`，本机 `vdid` 不在 `members` 里                                                                                   | 与本机事实矛盾：同一空间里的清单只增不减成员（合并是并集，§6.3；撤销会换空间，§6.5），本机曾是成员 | 等待并标 `VAULT_INTEGRITY`；停用引用与钥匙不动；出口：重置 `reopen`                                                                                 |
| `STALE`、`Absent`、`Unknown`                                                                                               | 不能确定                                                                                           | **等待**：`VAULT_REOPEN_PENDING`，退避重试；出口：重置 `reopen`                                                                                     |

本机被撤销时，ADR-019 的撤销会让本机离开机器空间（同步规格 §6.15），表现为第一行的「`space_id` 不是本机当前的机器空间」这一本机事实，而不是某份清单里少了本机。用恢复码打开备份（§6.6）也落到 `OFF`，没有停用引用，直接走加入。

`rauth_pending` 是独立标志（§6.6）。`OFF`、`REKEYING` 时不读写任何 `v/` 文档；`JOINING` 只读写它的加入流程列出的文档。

**同步等级**（ADR-020 §5.1 的 `vault1`）：同步规格 §6.17 定义「等级 2 = 等级 1 + 能力 `vault1`」，密钥库的 `v/` 文档只在名册 `level ≥ 2` 时读写。打开密钥库同步（锚、加入、用恢复码加入、重新打开）的第一步调用同步规格 §6.17.1 的 `sync::require_level(2)`（它读名册之前先执行同步规格的 `reconcile()`，名册里有待生效的 `want` 时会先尝试让它生效；密钥库这边的调用方式不变）：`Ok` → 继续；`Err(SYNC_LEVEL_INCOMPATIBLE)` → 不打开，返回 `VAULT_LEVEL_INCOMPATIBLE`（列出要升级的电脑），也不写任何 `v/` 文档。不认识 `vault1` 的电脑不列 `v/` 前缀，不受影响。

### 5.6 同步与恢复的状态机、不变量与可执行模型（II）

可执行模型 `apps/desktop/native/vault/tests/vectors/model.mjs`（Node ≥ 18，无依赖；`node apps/desktop/native/vault/tests/vectors/model.mjs`）是第 II 部分判定表的检验工具。**只在下面「模型覆盖范围」表标为「覆盖」的判定上，正文与模型不一致时以模型为准**（并改正文）；表里标为「不覆盖」的内容以正文为准。改动不覆盖的内容时，要么先扩模型，要么在这张表里登记。

**模型的范围**：2～3 台诚实电脑，单个条目，抽象的钥匙与文档（钥匙是名字，认证 = 手里有那把钥匙）。模型的一个动作原则上是一次云端请求或一个本机写事务（例外见覆盖表「动作粒度的例外」一行）。崩溃点是模型动作之间的每个位置。**四种 CAS 结果（成功、成功但响应丢失、409、网络失败）只在调用模型 `cas()` 的五处穷举**：CHANGE 的占位与切换、CREATE / INPUT 的清单 CAS、建锚 CAS、恢复码加入的合并；其余云端写入（批准的写封装、条件删除与合并，指针与恢复封装的上传，墓碑清理）只按模型里写明的分支处理，没有独立的响应丢失、网络失败分支；另有并发的另一台电脑、永久离线的电脑、中继回放任意一份历史 `v/m`（只在 `CHG1R`、`REOPEN` 开启）、读失败（只在 `REOPEN` 开启）；攻击场景里还有拿到新配对码的被撤销电脑，它知道的钥匙随执行累积（写给它的封装一出现就记住，之后封装被删或覆盖也不忘）。每个状态检查不变量；每个可能停留的状态都**实际执行**它的用户出口（§6.0.6 的本机事务），对「执行出口」这一步检查步骤单调与高水位（与普通动作相同），再对执行后的状态检查其余不变量。`--deep` 把崩溃与响应丢失的次数各加一，不会增加新的事件种类。r1～r8 评审给过的反例，模型里都有对应的旧规则开关，默认运行时逐条验证旧规则会变红（`--list` 列出对照）；另有一条变异对照 `MUT-EXIT`（出口事务清空 keyring），验证出口检查本身不是空转。

**不变量**：

| 编号  | 不变量                                                                                                                                                                           |
| ----- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| INV-1 | 没有已认证的证据不放弃、不删钥匙：放弃一个操作时，它在云端确实不会再生效；本机引用的钥匙都在 keyring；云端仍需要的钥匙不删（用户重置除外）                                       |
| INV-2 | 被撤销者不进入新空间、新纪元的信任：诚实电脑在新空间里在用或登记的钥匙，被撤销者都不知道；诚实成员写的清单里，每个成员都在这个空间里经过用户确认（建锚、核对码批准、恢复码加入） |
| INV-3 | 已提交的事实不回退：操作步骤不倒退；已进入的新空间不回到旧空间；云端指针的纪元不倒退；墓碑清理不删较新的状态                                                                     |
| INV-4 | 高水位单调：同一空间里 `(e, ver)` 不减（`ACTIVE`、`JOINING`、停用引用各自的高水位）                                                                                              |
| INV-5 | 正常路径收敛：没有攻击者时（允许崩溃、响应丢失、并发、离线与用户的正常操作），每个**终止状态**（没有后继的状态）都达到该场景的目标。不检查不终止的循环与公平性                   |
| INV-6 | 每个等待态都有用户出口（§6.0.6），执行出口这一步满足 INV-3、INV-4，执行之后其余不变量仍成立                                                                                      |
| INV-7 | 撤销边界：新空间里诚实电脑接受的同步状态只来自 BV ∪ 保留电脑的自有写入（及之后的正常写入）                                                                                       |
| INV-8 | 核对证据只指向本机用恢复码解开过的那份恢复封装；显示「已核对」时它属于在用的空间与纪元                                                                                           |

**九个流程**（持久状态 → 事件 → 去向；「判定」= §6.0 的 `observe` 加 §6.0.5 那一行；崩溃后从判定或下一步继续，内存状态全部丢弃）：

| 流程                        | 持久状态                                                                                                     | 事件与去向                                                                                                                          |
| --------------------------- | ------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- |
| 接收清单（§6.2）            | `ACTIVE`                                                                                                     | `CURRENT` 且 `ver` 更大 → 吸收；`ADVANCED` → 有操作行时交给操作的判定，否则采用新纪元；其余不动                                     |
| 建锚（§6.4）                | `JOINING/ANCHOR`（登记了 VK_0）                                                                              | CAS 0 成功 → 完成；不确定 → 判定：`Absent` 重传，`CURRENT`（登记钥匙认证）完成，其余等待                                            |
| 核对码加入（§6.4）          | `JOINING/SAS` 申请中 → 登记了 VK_e 与批准方；批准方有 `vault_approvals` 行（绑定空间、纪元、VK、批准方身份） | 收到封装、用户确认 → 登记；判定：`CURRENT` 且本机在成员里 → 完成；`ADVANCED`（受信封装来自批准方）且在成员里 → 完成并采用；其余等待 |
| 恢复码加入（§6.6）          | `JOINING/RECOVERY`（登记了 VK_e、`K_rauth`、受信成员、核对证据）                                             | 合并 CAS；判定：在成员里 → 完成（`CURRENT`）或完成并采用（`ADVANCED`）；`CURRENT` 不在成员里且 `next = null` → 重做合并；其余等待   |
| 撤销·发起方（§6.5）         | `REKEYING` + `vault_rekey(INITIATOR)` + BV → 建锚                                                            | 冻结；新空间可用后按建锚进入 `JOINING/ANCHOR`，BV 文档在 `v/m` 之前上传；完成时重建（BV ∪ 冻结后的自有写入）                        |
| 撤销·保留方（§6.5）         | `REKEYING` + `vault_rekey(RETAINER)` → 核对码或恢复码加入                                                    | 切面；用户在本机加入新空间；完成时重建（新空间已认证状态 ∪ 自有写入）                                                               |
| 更换恢复码 `CHANGE`（§6.6） | `vault_epoch_change`：`PREPARED` → `CLAIMED`                                                                 | 占位成功 → `CLAIMED`（同时进高水位）；切换成功 → 采用并删行；不确定 → 判定（§6.6 表 C1～C7）                                        |
| 生成 / 补输入（§6.6）       | `vault_epoch_change`：`PREPARED`                                                                             | 清单 CAS 成功 → 提交事务（吸收、删行、放行 `v/r`）；不确定 → 判定（§6.6 表 K1～K6）                                                 |
| 重新打开同步（§5.5）        | `OFF` + 停用引用                                                                                             | 判定：在成员里 → `ACTIVE`（或并采用）；`CURRENT` 不在成员里 → 等待并标完整性；其余等待                                              |

**模型里的场景**（`--list` 打印同一张表）：`CHG1` 更换恢复码与取消占位、指针补发、LK 轮换；`CHG1R` 同上加中继回放；`CHG2` 两台同时更换；`CRT` 两台同时生成、后台补写；`INP` 两台用同一个恢复码同时补输入；`REOPEN` 重新打开（回放、读失败）；`SASJ` 核对码加入与并发更换（批准分登记、写封装、合并三步，各步可崩溃）；`SASR` 批准方写了封装后永久离线，申请方重置、重新申请、另一台批准；`APVX` 批准登记之后发起撤销、新空间纪元又从 0 开始（r8 评审 R8-P1-01 的时序）；`APVE` 分步批准期间另一台更换恢复码，批准方采用新纪元；`RECJ` 恢复码加入、并发更换与修复恢复封装；`RKC` 撤销换空间（保留电脑重新加入并重建；发起方冻结后写入；加入期间发起方更换恢复码）；`RKC2` 重建回退到较旧的基准；`RKX` 被撤销者拿到新配对码混入；`TOMB` 墓碑清理与并发恢复。

**模型覆盖范围**：

| 内容                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | 模型   | 说明                                                                                                                                                           |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `observe` 的新鲜度与认证来源、R-ACK（含恢复加入的合并）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | 覆盖   | 全部场景                                                                                                                                                       |
| CHANGE 表 C1～C7、取消占位                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | 覆盖   | `CHG1`、`CHG1R`、`CHG2`                                                                                                                                        |
| CREATE / INPUT 表 K1～K6、恢复封装冲突（MAC 规则）、后台补写                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | 覆盖   | `CRT`、`INP`                                                                                                                                                   |
| 接收清单、采用新纪元、待轮换 LK、跨纪元指针替换                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | 覆盖   | `CHG1` 等                                                                                                                                                      |
| 建锚、核对码加入（含分步批准、遗留封装）、恢复码加入、§6.4「完成」的顺序与发件边界                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | 覆盖   | `SASJ`、`SASR`、`APVX`、`APVE`、`RECJ`、`RKC`                                                                                                                  |
| 批准的四个动作（登记、写封装、条件删除遗留封装、合并清单）在动作之间可崩溃、可被并发打断；重启从写封装续做；登记的有效性核对（空间、纪元、VK、身份、申请仍在）；停用旧空间、采用新纪元时作废登记；出口「取消批准」                                                                                                                                                                                                                                                                                                                                                                                                                                   | 覆盖   | `SASJ`、`SASR`、`APVX`、`APVE`；条件删除按读到的那一份原子执行（即以修订号为前提），两次请求之间别的批准方可以写入                                             |
| 动作粒度的例外（以下都不覆盖）：批准的第 1～3 步（列出申请、重新读申请、用户确认、登记）合成一个动作；申请方收到封装与用户确认合成一个动作；批准的写封装、条件删除、合并不经 `cas()`，没有响应丢失、网络失败分支；合并在同一个动作里写云端清单、R-ACK、删登记，没有「云端合并已成功、本机还没 R-ACK 与删登记」的崩溃窗口；条件删除把读修订号与删除合成一步，没有「读到之后被别人写入、删除返回 409」的过程；申请的 `JOIN_TTL` 过期与用户取消申请只在批准方已放弃这条申请、且没有给它的封装时发生；申请方重置 `join` 只在还不在清单里、或清单纪元已变时发生；重新申请的次数有上限（`APVE` 两次；`SASR` 在批准方永久离线之后两次，之前一次；其余一次） | 不覆盖 | 以 §6.4 正文为准                                                                                                                                               |
| 撤销：冻结、切面、读基准、重建、冻结后写入、加入期间换纪元                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | 覆盖   | `RKC`、`RKC2`、`RKX`（单个条目）                                                                                                                               |
| 重新打开同步                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | 覆盖   | `REOPEN`（当前清单与回放旧清单；新纪元分支只经通用的 `ADVANCED` 规则）                                                                                         |
| 用户出口的本机事务（重置 `join`、`recovery_op`、`reopen`，取消批准，`REKEYING` 时关闭同步）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | 覆盖   | 每个停留状态都执行一次，检查这一步与之后的状态；重置之后的重新加入只在 `SASR` 里完整走一遍                                                                     |
| 核对证据的绑定（空间、纪元、恢复版本、VK、解开过的那份文档）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | 覆盖   | `RECJ`、`RKC`                                                                                                                                                  |
| 墓碑清理                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | 覆盖   | `TOMB`                                                                                                                                                         |
| 多个条目之间的交互、`vault_own_writes` 的历史行引用、`pinned`、`absorb_hlc`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | 不覆盖 | 以 §6.5、§6.1、§2.1 正文为准                                                                                                                                   |
| 发件表的逐条状态（`PENDING`/`DONE`/`VOID`）、正文回收、`v/c` 正文                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | 不覆盖 | 模型只看指针；以 §6.3 正文为准                                                                                                                                 |
| 核对与修复接口（`verify`/`repair` 的前置条件）、「核对证据被后来读到的不同摘要作废」                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | 不覆盖 | 以 §6.6 正文为准                                                                                                                                               |
| 不兼容文档（`Unknown(UPGRADE)`）、损坏指针的用户修复、`lk_wrap_json` 的重做                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | 不覆盖 | 以 §4.5.1、§6.3、§6.6 正文为准                                                                                                                                 |
| 关闭同步与重新打开之间又换过空间或纪元、用恢复码打开备份、`ACTIVE` 时关闭同步（含清掉批准登记）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | 不覆盖 | 以 §5.5、§6.6 正文为准；打开备份时清空批准登记只有单步用例 `R8-P1-01-backup`，不是穷举                                                                         |
| 不终止的循环、公平性（例如中继无限次回放）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | 不覆盖 | 尚未证明一般的最终收敛。中继无限次回放归入拒绝服务（ADR-020 T3、T7）；没有攻击时网络恢复后的内部活锁**不**归入拒绝服务，属于待补的证明（公平执行下的进展检查） |

## 6. 算法

### 6.0 读取、认证与判定（通则）（II）

凡是「读云端 → 决定本机怎么做」都经同一个函数 `observe`。各流程的判定只依据它的结果和本机已提交的状态。判定表与 `apps/desktop/native/vault/tests/vectors/model.mjs` 一致；只在 §5.6「模型覆盖范围」表标为覆盖的判定上，不一致时以模型为准，不覆盖的以正文为准。

#### 6.0.1 判定上下文

`ctx` 全部取自本机已提交的状态，不取自被读的文档：

| 状态              | 空间       | 高水位 `hw`               | 在用钥匙 | 登记钥匙                                  | 受信成员 `T`                             |
| ----------------- | ---------- | ------------------------- | -------- | ----------------------------------------- | ---------------------------------------- |
| `ACTIVE`          | `space_id` | `(epoch, manifest_ver)`   | `vk_fp`  | `vault_epoch_change.vk_fp`（`CHANGE` 时） | `vault_devices` 中未撤销的行（完整公钥） |
| `JOINING`         | `space_id` | `join_json` 的 `(e, ver)` | —        | `vk_fp`（加入时登记的）                   | `join_json.trust`（§6.4）                |
| `OFF`（停用引用） | `space_id` | `(epoch, manifest_ver)`   | `vk_fp`  | —                                         | `vault_devices` 中未撤销的行             |

`REKEYING` 不读任何 `v/` 文档。

**高水位只随本机已确认的事实前进（R-ACK）**：本机确认成功的每一次 `v/m` 写入（建锚、占位、切换、取消占位、`CREATE`/`INPUT`、批准时的合并、恢复加入的合并），都在记下这一步的同一个本机事务里按「接收清单」（§6.2）吸收这份清单；`JOINING` 时更新 `join_json.ver`。登记一个操作的事务，先吸收它所依据的那份清单。所以凡是早于本机已确认写入的清单，一律是 `STALE`。

#### 6.0.2 认证方式

| 文档                | 「已认证」的含义                                                                                                                                                                                                                               | 所需材料                                                                                                                      |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `v/m`、`v/i`、`v/c` | 外层合法（§4.5.1），外层 `e` 的 VK 拿得到，AEAD 认证通过，内层合法且与文档键一致                                                                                                                                                               | 外层 `e` 的 VK：在用钥匙或登记钥匙；或外层 `e > hw.e` 时，经**受信封装**取得：`v/w/<e>/<自己>` 按 §4.6 用 `T` 校验后解出的 VK |
| `v/w/<e>/<自己>`    | §4.6                                                                                                                                                                                                                                           | 本机身份私钥 + `T`                                                                                                            |
| `v/r/<e>.<rv>`      | 分两种，**不得混用**：**来源认证** = 外层合法、`rpk` 与 `rv` 等于已认证清单、`mac` 用 `K_rauth(S)` 验证通过（成员就能做）；**内容核对** = 来源认证之外，再用 `rsk` 解封装、解出的钥匙等于对应的 VK（只有用户这次正在输入恢复码时才能做，§6.6） | `K_rauth(S)`；内容核对另需 `rsk`                                                                                              |
| `v/j/<jid>`         | 不认证；只作为展示给用户核对核对码的申请                                                                                                                                                                                                       | —                                                                                                                             |

#### 6.0.3 结果

```text
observe(ctx, 逻辑键) -> Absent | Unknown(原因) | Auth(文档, 外层 e, 来源 src, 新鲜度 fresh)
  读失败、超时                                   → Unknown(NETWORK)
  404                                            → Absent
  不合 §4.5.1：不兼容 / 损坏                       → Unknown(UPGRADE) / Unknown(CORRUPT)
  §6.0.2 的材料拿不到                             → Unknown(NO_KEY)
  认证失败                                       → Unknown(CORRUPT)
  否则 Auth：
    src：认证靠的是哪把钥匙
      INUSE = 在用钥匙；OPKEY = 登记钥匙；WRAP(发送方) = 受信封装解出的钥匙
    fresh（只对 v/m，相对 ctx.hw，要求空间相同）：
      外层 e < hw.e，或 e = hw.e 且 ver < hw.ver   → STALE    （比本机已提交的旧）
      e = hw.e 且 ver ≥ hw.ver                    → CURRENT
      e > hw.e，且 e ≤ 清单的 ehi、本机在 members 里 → ADVANCED
      e > hw.e 但不满足后两条                       → Unknown(CORRUPT)
```

`src` 与 `fresh` 是两个独立的维度：`ADVANCED` 可以由 `OPKEY` 认证（本机的 `CHANGE` 已经切换），也可以由 `WRAP` 认证（别人换的纪元）。判定表必须同时看两者。损坏、不兼容的文档是 `Unknown`，**不是** `Absent`。

#### 6.0.4 前提与授权

1. **信任与钥匙只随「已认证、且不比本机旧」的状态改变**。改 `vault_meta`、`vault_devices`，删钥匙，放弃进行中的操作，只能依据 `fresh ∈ {CURRENT, ADVANCED}` 的 `Auth`，或下表的本机事实，或用户重置（§6.0.6）。
2. **`Unknown` 与 `STALE` 不授权任何改变**：结论是等待，状态显示原因（`VAULT_INTEGRITY`、`VAULT_UPGRADE_NEEDED`、`VAULT_EPOCH_PENDING` 等只是诊断标签），按 1、2、4…分钟退避，最长每小时一次。它们也不阻止下面第 4 条由本机事实授权的动作。
3. **`Absent` 只授权两件事**：重传本流程自己发件表里的 CAS 0 文档（CAS 保证不会盖掉别人写的）；墓碑清理的本机一半（§6.13）。
4. **本机已提交的事实授权的动作**（读到的文档只提供修订号与外层字段，不作为信任依据）：

| 动作                                             | 授权它的本机事实                                                                          | 对读到的文档的要求                                                    |
| ------------------------------------------------ | ----------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| 重传发件表里的记录（§6.3）                       | 这条记录在发件表里、`PENDING`、属于在用空间与纪元（带 `cid` 的还要满足 §6.6 的放行条件）  | 不可变文档 409 时按 §6.3 比较字节                                     |
| 旧纪元指针替换（§6.3、§6.6 补发）                | 本机已提交采用纪元 `E`；要写的是本机 `vault_sync` 里已接受的版本或自有写入（`vrev` 不变） | 外层合法，外层 `e < E`；不读内层；CAS 用读到的修订号                  |
| 恢复封装的来源认证（§6.6「恢复封装冲突」、补写） | 本机持有在用空间的 `K_rauth`                                                              | §6.0.2 的来源认证；结论只是「已有一份恢复封装」，不是「已核对」       |
| 墓碑清理的本机删除（§6.13）                      | 本机这一行满足清理条件，且有匹配的清理任务                                                | 云端是同一份墓碑才条件删除云端；404 也可以只删本机；其余 → 本机也不删 |

5. **只有三种依据可以清理钥匙或放弃操作**：`CURRENT` / `ADVANCED` 的已认证状态证明本次操作不会再生效；本机事实证明引用已失效（keyring 里没有这把钥匙、本机已换到别的机器空间）；用户重置。
6. **已认证但内容不同 ≠ 失败**：可变文档在本次写入之后可能被别的成员合法推进。判定问的是「本次写入是否已经包含在 `CURRENT` / `ADVANCED` 的状态里」，不是「云端是否还等于本次写入的字节」。

#### 6.0.5 总表

九个流程在 `observe(v/m)` 的每种结果下怎么做（「等」= 前提 2；细节见各节）：

| 流程                       | `Absent`         | `Unknown` / `STALE` | `CURRENT`                                                    | `ADVANCED`                                                                |
| -------------------------- | ---------------- | ------------------- | ------------------------------------------------------------ | ------------------------------------------------------------------------- |
| 接收清单（§6.2）           | 等               | 等                  | `ver` 更大才吸收                                             | 有 `vault_epoch_change` 行 → 交给那个操作的判定；否则 `WRAP` → 采用新纪元 |
| 建锚（§6.4）               | 重传本次的 `v/m` | 等                  | `OPKEY` → 完成                                               | 不可达（§6.4）                                                            |
| 核对码加入（§6.4）         | 等               | 等                  | 本机在 `members` → 完成；不在 → 等                           | `WRAP` 且本机在 `members` → 完成并采用；否则等                            |
| 恢复码加入（§6.6）         | 等               | 等                  | 在 → 完成；不在且 `next = null` → 重做合并；`next` 非空 → 等 | `WRAP` 且本机在 `members` → 完成并采用；否则等（恢复码可能已被更换）      |
| 撤销·发起方（§6.5）        | 同「建锚」       | 同「建锚」          | 同「建锚」，完成时重建                                       | 不可达                                                                    |
| 撤销·保留方（§6.5）        | 同所用的加入方式 | 同所用的加入方式    | 同所用的加入方式，完成时重建                                 | 同所用的加入方式，完成时重建                                              |
| `CHANGE`（§6.6）           | 等               | 等                  | 表 C1～C3                                                    | 表 C4～C6                                                                 |
| `CREATE` / `INPUT`（§6.6） | 等               | 等                  | 表 K1～K4                                                    | 放弃本次，再采用（K5）                                                    |
| 重新打开同步（§5.5）       | 等               | 等                  | 本机在 `members` → `ACTIVE`；不在 → 等并标 `VAULT_INTEGRITY` | `WRAP` 且本机在 `members` → `ACTIVE` 并采用                               |

凡是「等」的格子，都有 §6.0.6 的用户出口。`v/i` 与 `v/r` 不改信任状态，按 §6.2、§6.3、§6.6 与上面第 4 条处理。

#### 6.0.6 用户出口与重置

每个可能长时间停留的状态都有一个只改本机的出口。出口不撤回任何云端提交，不删本机条目的值；确认框说明「云端可能已经生效，也可能没有」；使用记录 `SYNC_RESET`。

| 等待态                                | 出口                         | 本机事务                                                                                                                                                                                    | 之后怎样与云端重新对上                                                                                                                                            |
| ------------------------------------- | ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `JOINING`（任一 `join_json.via`）     | 重置 `join`                  | 回到进入前的状态（有 `vault_rekey` 行回 `REKEYING`，否则 `OFF`）；`join_json`、`vk_fp`、`rauth_fp` 置空（钥匙按保留集合删除）；这个空间的 `PENDING` 发件改 `VOID`；删除 `v/j/<jid>`（尽力） | 重新加入。`ANCHOR` 时确认框额外警告：若本机建的锚其实已经生效，清掉 VK_0 后这个空间的密钥库将无人能读，只能另建                                                   |
| 有 `vault_epoch_change` 行            | 重置 `recovery_op`           | 删除这一行，带本次 `cid` 的发件改 `VOID`；登记的钥匙按保留集合处理；界面提示用户保留新恢复码，同步恢复后用「核对恢复码」确认是否生效                                                        | 已经生效的经正常路径对上：清单的 `rauth`/`rpk` 由接收清单写入；`CHANGE` 已切换的纪元经本机写过的自封装 `v/w/<t>/<自己>`（§4.6）采用；只占了位的由「取消占位」释放 |
| 有 `vault_approvals` 行（批准进行中） | 取消批准                     | 删除这一行（`scope = approval`，带 `jid`）；不写云端                                                                                                                                        | 已写的封装留作遗留封装；申请方重置 `join` 后重新申请，任一成员批准时按 §6.4 第 4 步处理                                                                           |
| `OFF` 且重新打开在等待                | 重置 `reopen`                | 清掉停用引用（钥匙按保留集合删除）                                                                                                                                                          | 走 §6.4 的加入（§6.5「跨空间加入」处理旧的同步状态）                                                                                                              |
| `REKEYING`                            | 「加入新空间」或「关闭同步」 | 前者进入 `JOINING`（§6.5）；后者见 §5.5「关闭同步」                                                                                                                                         | 加入完成时重建；关闭后本机值全部保留为 `DETACHED`                                                                                                                 |

**绑定到具体的一次操作**：`GET /status` 返回 `vault_meta.gen`；重置请求是 `POST /sync/reset {scope, gen}`，事务里核对 `scope` 与当前状态相符、`gen` 等于当前值，任一不符 → `VERSION_CONFLICT`（界面重新读取）。`gen` 在每个改变 `sstate`、`join_json`、`vault_epoch_change`、`vault_rekey`、`vault_approvals` 或停用引用的事务里加一，所以确认框打开之后又换了一次操作（哪怕状态名相同），旧的确认不会作用到新的操作上。

### 6.1 本机写入

条目的每次本机修改（新建、改、删；勾选同步、停止同步、重新同步属于第 II 部分）是**一个**写事务（`store.run_write`），顺序固定：

```text
1  写入防线检查名字与备注（§6.9）；上限检查（§1）；用户路由的前置条件（§8.3：version 相同，或「条目不存在」）
2  （E1）若这次写入要产生同步版本（§5.1「本机写入」表里写了「新 vrev」的行）：
     hlc ← sync::tx_hlc(tx)（同步规格 §2.3.1；None → 拒绝这次写入，界面上不该出现）；
     wid ← 16 随机字节；vrev ← (hlc, site, wid)
3  旧值（若有）进 vault_item_history（§5.1 表的 reason，带旧值的 vault_items.vrev）
4  按 §5.1 表写 vault_items（新值用 K_local(lk_active) 加密，§4.4；version = 新版本号，见下）；vault_sync 由 E1 写
5  （E1）若第 2 步分配了 vrev：
     vault_own_writes ← upsert (item_id, vrev, state, history_id = NULL, uploaded = 0)
     若 vault_meta.sstate = ACTIVE：按 §4.5 以在用纪元生成文档（active 时先正文、后指针；deleted/detached 只有指针），
         外层明文写进 vault_outbox（PENDING）；同一条目更早的 PENDING 指针文档改 VOID（它们的正文地址进回收队列）
     若 sstate = REKEYING：不生成文档，加入新空间完成时由重建补（§6.5）
6  使用记录（§6.14）
提交；提交后通知匹配器重建（§6.9）与上传器（§6.3）
```

**版本号**（`vault_items.version`、`vault_grants.version`）：凡是改变一行里用户看得到的内容（名字、值、备注、`mode`；授权的任何字段与 `status`）的事务——本机写入、`apply`（§5.1）、`reset`（§6.5）、历史恢复、迁移或格式升级——都在同一事务里令 `vault_local.version_seq = version_seq + 1`，并把这一行的 `version` 设成它；新建的行（包括同一个条目 ID 删除后被重建：远端恢复、`reset`、历史恢复）也一样。`version_seq` 全库共用、只增，所以同一个 ID 删除重建后的 `version` 一定大于删除前的任何值，拿着旧 `version` 的请求不会误通过。只改 `last_used_at` 不推进。

（II）接受远端版本（§5.1 的 `apply`）把本机值换掉时，若 `vault_own_writes` 里该条目是 `active` 且 `vrev` 等于被换掉的那一版，同一事务把它的 `history_id` 设成刚写的历史行。

### 6.2 接收（II）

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

### 6.3 上传（II）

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

### 6.4 打开同步与加入（II）

三种加入（`join_json.via` = `ANCHOR` / `SAS` / `RECOVERY`）共用一个形状：

1. **登记**：钥匙先落盘（§3.2），再一个写事务：`sstate = JOINING`、`space_id`、`vk_fp`（`RECOVERY` 还有 `rauth_fp`）、`join_json`、`gen + 1`。
2. **发布**：本流程自己的 CAS。
3. **判定**：§6.0.5 对应的那一行。宿主启动时，`JOINING` 一律从判定开始。
4. **完成**：一个写事务（下）。

`join_json` = JCS `{via, e, ver, trust, jid, expires_at, rv, rdoc}`，不用的字段为 `null`：

- `e`、`ver`：这次加入的高水位（`ctx.hw`），本机确认的合并写入按 R-ACK 推进 `ver`。
- `trust`：`[{id, pk}]`，判定用的受信成员 `T`。`ANCHOR` 为空；`SAS` 是用户核对过核对码的批准方；`RECOVERY` 是用户确认过的清单 `M` 的 `members`。
- `jid`、`expires_at`：`SAS` 申请中。
- `rv`、`rdoc`：`RECOVERY` 用恢复码解开过的那份 `v/r` 的恢复版本和外层明文的 SHA-256 hex。

`sstate = JOINING` 当且仅当 `join_json` 非空（CHECK）。加入完成、重置、取消、过期的事务都在同一事务里把它置空，所以这份临时依据没有别的生命周期。

**完成**（三种共用；判定用的那份已认证清单记为 `M`）。有 `vault_rekey` 行时，事务之前先按 §6.5「读基准」读齐新空间的基准，读不全就留在 `JOINING`、稍后再判定。然后一个写事务，**顺序固定**：

```text
1 装钥匙与清单：sstate = ACTIVE；epoch、manifest_ver、rpk、rv、rauth_fp 取 M（M 的 rauth 与登记的不同 → 先落盘）；
    M 是 ADVANCED → vk_fp 换成受信封装解出的 VK（已落盘），lk_rotate_rv = M.rv；**不做**「采用新纪元」第 b 步的作废与补发
  vault_devices 按 M 重建：trust 里的批准方 DIRECT，自己 SELF，其余 MANIFEST
2 定同步状态的来源（§6.5）：
    有 vault_rekey 行且 new_space = space_id → 重建（§6.5）
    否则 sync_space 非空且 ≠ space_id      → 跨空间加入（全部脱离，§6.5）
    否则                                      → 保留（同一空间重新加入；没有同步状态的新电脑什么都不做）
  之后 sync_space = space_id
3 生成发件（只依据第 2 步之后的状态，用 M 的纪元）：
    重建 → 只为结果是自有写入的条目生成文档（§6.5）
    跨空间加入 → 不生成
    保留且 M 是 ADVANCED → 对第 2 步之后仍在的 vault_sync 行按「采用新纪元」第 b 步的补发规则生成
  这个空间里其余 PENDING 发件一律 VOID（它们生成于第 1 步之前的状态）
4 RECOVERY：recovery_checked_json = {space_id, join.e, join.rv, fp(登记的 VK), join.rdoc}
  join_json = NULL；gen + 1
提交后：拉取全部 v/i（§6.2）；keyring 删除不再被引用的钥匙；lk_rotate_rv 非空 → §6.6「待轮换 LK」
```

**完成事务结束时的发件边界**（断言，WI-09 在调试构建里检查）：这个空间里每一条 `PENDING` 发件，要么来自第 3 步，要么是第 3 步之后同一事务生成的；撤销重建时，第 3 步只含自有写入的结果。所以 BV 之外、又不是自有写入的旧空间状态，不会经发件表进入新空间（r7 评审 R7-P1-02；模型 `RKC` 在加入期间让发起方更换恢复码，验证了这条路径）。

**锚**（空间里第一台；撤销发起方建新空间也用它，§6.5）：

```text
1  sync::require_level(2)（§5.5）；生成身份（若没有）；VK_0 ← 随机，落盘
2  登记：space_id = S，vk_fp = fp(VK_0)，join_json = {via: ANCHOR, e: 0, ver: 0, trust: []}；
   同一事务把 v/m 生成进发件表：外层 e = 0，内层 {v: 1, ver: 1, level: 1, ehi: 0, members: [自己, via anchor],
   revoked: [], rpk: null, rv: 0, rauth: null, next: null}（撤销发起方的不同之处见 §6.5）
3  发布：先传发件表里的其他文档，最后 v/m 以修订号 0 CAS 创建
4  成功 → 完成（M = 本次写的清单）；其余 → 判定：
     Absent           → 重传同一份 v/m
     CURRENT，OPKEY    → 完成（M = 读到的清单）
     其余              → 等待；提示「这个空间里可能已有别的电脑建的密钥库」；出口：重置 join
```

`ADVANCED` 不可达：完成之前本机不批准任何电脑（批准要求 `ACTIVE`），清单里也没有 `rauth`（恢复码在完成之后才写，§6.5、§6.6），所以除本机之外没有人能持有这个空间的 VK。模型 `RKC` 场景对发起方逐状态断言了这一点。

**加入**（申请方，`join_json.via = SAS`）：

```text
1  sync::require_level(2)；生成身份（若没有）；jid ← 16 随机字节；CAS 0 写 v/j/<jid>：{at, jid, name, pk, vdid}
   一个写事务：sstate = JOINING，space_id，vk_fp = NULL，join_json = {via: SAS, jid, expires_at = now + JOIN_TTL, ...}
2  轮询 v/w/<e>/<自己的 vdid>（e 取 v/m 的外层 e，未认证，只用来定位）；外层 jid 不是本次申请的封装不看（遗留的旧封装，§6.4「批准」）
3  收到封装：fpk 对应的 vdid = from；显示 sas(level, spaceId, jid, 自己的 pk, fpk)，用户在本机确认「一致」
   不一致、用户取消或满 JOIN_TTL → 回到进入前的状态（§5.5）；删除 v/j/<jid>（尽力）
4  K_wrap（§4.1，AAD §4.3「成员封装」）解出 VK_e；落盘；
   登记：vk_fp = fp(VK_e)，join_json = {via: SAS, jid, e, ver: 0, trust: [{id: from, pk: fpk}]}（此后不按 JOIN_TTL 过期）
5  判定（§6.0.5「核对码加入」）
```

**批准**（任一成员，USER，`ACTIVE`）。批准要发布两次（封装、合并清单），中间可能崩溃，所以先登记：

```text
1 列出 JOIN_TTL 之内、vdid 与 pk 相符的 v/j/*；用户打开一条时显示 sas(level, spaceId, jid, 申请方 pk, 自己的 pk)
2 用户点「一致，批准」：重新读这条申请，jid、vdid、pk 与显示时完全相同才继续；清单 next 非空 → VAULT_RECOVERY_CHANGE_BUSY
3 登记（一个写事务）：vault_approvals ← (jid, vdid, pk, space_id, e = 在用纪元, vk_fp, approver_vdid = 本机 vdid,
    approver_pk = keyring 的 id.pk)；gen + 1。有登记行期间本机不发起 CHANGE（VAULT_RECOVERY_CHANGE_BUSY）
4 核对登记仍有效（见下面「批准登记的生命周期」）；无效 → 删登记，提示「批准已失效，请让对方重新申请」，结束
  重新读 v/j/<jid>：Absent、超过 JOIN_TTL、或 vdid、pk 与登记的不同 → 删登记，提示，结束
  写封装 v/w/<e>/<vdid>（登记的 space_id 与 e，VK 是登记的 vk_fp；CAS 0，外层带 jid，§4.5）；409 → 读出现有的那一份：
    外层 jid 是本次、from 是本机      → 本次的重试，继续
    外层 jid 是本次、from 是别的成员  → 这条申请已由另一台批准：删登记，提示，结束
    外层 jid 不是本次（遗留封装）     → 以读到的修订号条件删除，然后从第 4 步重来；条件删除 409 → 从第 4 步重来
5 核对登记仍有效；CAS 合并清单加入申请方（by = 自己，via = sas；前提 next = null、外层 e 等于登记的 e；
  申请方已在 members 就不改成员表）
    成功 → R-ACK；vault_devices 写申请方（DIRECT）；删登记；使用记录 DEVICE_APPROVE
    前提不满足（有换纪元占位或已换纪元）→ 删登记，提示「批准被换恢复码打断，请让对方重新申请」
宿主启动时有 vault_approvals 行 → 核对有效性；有效才从第 4 步续做，无效只删除
```

- **「封装已发布」与「成员资格已提交」是两件事**：申请方只在 `CURRENT` 清单里有自己时完成（§6.0.5）；封装只是钥匙的来源。
- **为什么可以删遗留封装**（r7 评审 R7-P1-03，r8 评审改写依据）：封装键 `v/w/<e>/<vdid>` 不含 `jid`，同一台申请方在同一纪元只有一个封装位置。删除的依据是**本次用户批准授权的替换动作**：用户刚在本机核对了这条申请，登记仍有效，申请仍在；为了把钥匙交给这条申请，替换掉占着位置、外层 `jid` 不是本次的那一份。外层 `jid` 未经认证，**不能**当作「那份封装属于已放弃的申请」的证明，它也可能属于同一台电脑另一条并发或更新的申请。删错的后果只在可用性：那条申请收不到自己 `jid` 的封装，停在等待，出口是重置 `join`。成员资格与信任不受影响：申请方只接受外层 `jid` 是本次申请、且用户核对过核对码（含 `jid` 与批准方公钥）的封装，钥匙来自用户核对过的批准方；挑错了，核对码对不上，用户不会确认。
- **批准方永久离线**（写了封装、没合并）：申请方停在「本机不在 `members`」的等待；出口是重置 `join` 后重新申请（新 `jid`），任一成员批准时按第 4 步处理遗留封装（模型 `SASR`）。
- 封装写了、合并被换纪元占位抢先而放弃：同上，申请方经重置重新申请。
- 合并成功、申请方完成之前另一台成员换了纪元：新纪元给申请方的封装来自换纪元的那台，不是批准方，申请方不认（§6.0.5 只认 `join_json.trust`），停在等待。出口是重置 `join` 后重新申请；批准方按第 4 步替换那份封装（外层 `jid` 为 `null`），合并时申请方已在 `members`，不改成员表（模型 `APVE`）。

**批准登记的生命周期**（r8 评审 R8-P1-01）。一行登记表示「用户在这个空间、这个纪元，以本机这个身份核对过这条申请」，授权范围只到这里：

- **有效** = `sstate = ACTIVE`，`vault_meta` 的 `space_id`、`epoch`、`vk_fp` 分别等于登记的 `space_id`、`e`、`vk_fp`，本机 `vdid` 与 keyring 的 `id.pk` 等于登记的 `approver_vdid`、`approver_pk`。第 4 步每次写云端之前、第 5 步合并之前、启动续做之前都核对。
- **失效只删除**：失效的行在发现的那个事务里删掉，提示「批准已失效，请让对方重新申请」；**不改用**当前空间、当前纪元或当前身份续做。那样做等于把用户在旧空间里的确认转移到新空间，绕过 D-2 = C 要求的在新空间重新核对。
- 下面这些事务同时删除登记行（`gen + 1`）。批准不经发件表（封装与清单都是直接 CAS），所以没有要作废的待传记录：

| 事件                                                 | 登记行                                                                      | 已写的封装                                                                                                           |
| ---------------------------------------------------- | --------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| 停用旧空间（冻结、切面，§6.5）                       | 全部删除                                                                    | 旧空间的文档此后不再读写                                                                                             |
| 关闭同步（§5.5，`ACTIVE` 时）                        | 全部删除                                                                    | 留在云端，成为遗留封装                                                                                               |
| 采用新纪元（§6.6 第 b 步）                           | 删除 `e` 小于新纪元的行                                                     | 旧登记失效；申请方可能尚未入册，也可能已入册但认证不了新纪元的封装（不来自批准方）；无法完成时经重置 `join` 重新申请 |
| 用恢复码打开备份（§6.6）                             | 全部删除（与 `vault_devices` 等一起清空）                                   | 原身份已清除；之后生成的新身份不续办                                                                                 |
| 用户「取消批准」（§6.0.6）                           | 删除这一行                                                                  | 同关闭同步                                                                                                           |
| 撤销、重置 `join`、重置 `reopen`、重置 `recovery_op` | 批准只在 `ACTIVE` 时进行，有登记行时本机不发起 CHANGE；撤销经停用旧空间清掉 | —                                                                                                                    |

- 身份只在没有身份时生成（上面「申请」第 1 步、建锚），失去身份只经打开备份，那里已清空登记；`approver_pk` 的核对是第二道防线。
- 同一有效上下文内的崩溃续做不变：空间、纪元、钥匙、身份都没变，从第 4 步续做（模型 `SASJ`、`SASR` 的崩溃边）。远端换码、撤销换空间、关闭同步、打开备份都落在上表的事务或有效性核对上，不只靠「有登记时本机不发起 CHANGE」（模型 `APVX`）。

### 6.5 撤销与撤销边界 BV（II）

接在同步规格 §6.15 上，密钥库的部分不阻止同步规格的撤销完成。按用户决定 D-2 = C（2026-12-10，ATM-D-790；ADR-020 §5.7）：**保留电脑经核对码或恢复码重新加入新空间，完成时重建**。发起方不给保留电脑写封装，任何电脑都不按同步名册或机器号接受封装。所以撤销没有专用的信任来源，只用 §6.4 已有的两种。

**发起方**：

```text
冻结（与同步规格 §6.15.1 第 1 步同一个写事务）:
  对每个 vault_sync 行 (id, r, s):
    s = active：正文可得（§3.1）→ 快照行带正文（name、kind、lk_ver、nonce、cipher 原样复制，不解密）；
                正文不可得 → 不进 BV（BV 只含本机真能拿出来的状态）
    s = deleted / detached → 快照行不带正文
  vault_rekey ← (INITIATOR, old_space, new_space = NULL)；vault_rekey_items ← 这些快照行（就是 BV）
  停用旧空间（与保留方切面相同，见下「停用旧空间」）
建新空间（同步规格 §6.15.1 第 3 步之后，新空间 S' 的密钥已有）:
  一个写事务 vault_rekey.new_space = S'；然后按 §6.4「锚」进入 JOINING（发布者是本机），不同之处：
    第 2 步的登记事务里，同时把 BV 生成为新空间纪元 0 的文档进发件表（space_id = S'；vrev 不变，不分配也不吸收 hlc）：
      active → 用 K_local(lk_ver) 解开，生成正文与指针；deleted / detached → 只生成指针（b = null），不碰正文
    初始清单：members = [自己]，revoked = 旧清单的 revoked，rpk / rv 照旧，rauth = null
    上传顺序：正文 → 指针 → 最后 v/m；v/m 是「新空间密钥库已建好」的提交点
  完成（§6.4）时做重建（下）
之后:
  用户在撤销确认框里输入了恢复码、R 还在内存 → 接着做 §6.6 的 INPUT（写 K_rauth(S') 与恢复封装）；
  否则 rauth_pending = 1（设置页提示「请输入恢复码」）
  界面提示：「请在其他保留的电脑上点『加入新空间』，并在这台电脑上批准」
```

**保留方**：

```text
切面（与同步规格 §6.15.2 切面同一个写事务）:
  vault_rekey ← (RETAINER, old_space, new_space = S')；停用旧空间（下）
加入新空间（USER）：按 §6.4「加入」（核对码，批准方是新空间里任一 ACTIVE 成员，最初只有发起方）
  或 §6.6「用恢复码加入」（新空间有恢复码之后）；完成（§6.4）时做重建
```

**停用旧空间**（冻结与切面共用，同一事务）：`sstate = REKEYING`；`vault_meta` 的 `space_id`、`epoch`、`vk_fp`、`rauth_fp`、`recovery_checked_json` 置空，`manifest_ver = 0`（`rpk`、`rv`、`lk_wrap_json`、`sync_space` 保留）；`vault_epoch_change` 若有则删除；`vault_approvals` 全部删除（§6.4「批准登记的生命周期」）；`vault_outbox` 里 `PENDING` 的改 `VOID`；`vault_item_history` 中被 `vault_own_writes.history_id` 引用的行 `pinned = 1`；`gen + 1`。此后不读写旧空间的任何 `v/` 文档；旧空间的 VK 与 `K_rauth` 不再被引用，按保留集合删除。

`REKEYING` 期间本机照常使用密钥，本机写入只记自有写入、不生成文档（§6.1 第 5 步）。出口见 §6.0.6：加入新空间，或关闭同步。

**读基准**（r7 评审 R7-P1-01）。重建的基准是「新空间此刻已认证的状态」，与本机旧空间的高水位无关，所以**不经过** §6.2 第 2、5 步（与在用纪元比较、与 `vault_sync` 比较），只复用格式、AEAD、键绑定与正文校验：

```text
纪元 E = 判定用的清单 M 的外层 e；钥匙 = §6.4「完成」第 1 步要装的那把 VK_E
列举新空间全部 v/i：
  外层不合 §4.5.1          → 读不全（损坏的按 §4.5.1 记诊断）
  外层 e ≠ E               → 读不全（旧纪元的指针还没被成员补发，或 M 已不是最新：稍后重新判定）
  K_ptr(E) 解开、内层合法、id 与文档键一致（§6.2 第 3、4 步）→ base[id] = (r, s)
  s = active → 取正文，按 §6.2 第 6 步校验（地址、AEAD、id、上限）；取不到 → 读不全
不读、不比较本机的 vault_sync
```

例：基准 `v10`、本机旧状态 `v30`、没有自有写入 → base 里是 `v10`，重建回退到 `v10`，`v30` 进历史（模型 `RKC2`；若按 §6.2 第 5 步过滤，`v10` 会在形成 base 之前被丢掉）。

**重建**（发起方与保留方共用；在 §6.4「完成」的事务里做，读基准在事务之前）：

```text
事务之前：按下面的「读基准」得到 base[id] = (r, s, 正文 | 无)；读不全 → 留在 JOINING，稍后再判定
事务里，对 ids = base 的键 ∪ 本机 vault_sync 的键 ∪ vault_own_writes 的键:
  own = vault_own_writes[id]，且 own.vrev > base[id].r（base 没有这个 id 时视为 −∞），
        且（own.state ≠ active，或这一版正文可得：history_id 指向的历史行，或 vault_items.vrev = own.vrev）
  result = own 存在 ? own : base[id]
  reset(id, result)（下表）
  result 是 own → 按 M 的纪元生成文档进 vault_outbox（deleted/detached 只有指针），own.uploaded = 0（这就是 §6.4「完成」第 3 步的全部发件）
sync::absorb_hlc(tx, 全部取自 base 的 result 里 r 的 hlc 最大值)（没有就不调用）
删除 vault_rekey、vault_rekey_items；pinned 归零
```

`reset(id, result)`：把本机这一条设成 `result`，不要求 `result.r` 大于本机（基准可能比本机旧，这正是撤销边界要做的回退）。本机现在的值与 `result` 不同就先进历史 `REKEY`（脱离后改过的私有值用 `DETACHED_LOCAL`）：

| `result`                                     | `vault_sync`    | `vault_items`                                                                             |
| -------------------------------------------- | --------------- | ----------------------------------------------------------------------------------------- |
| 不存在（本机有、新空间没有、也不是自有写入） | 删除这一行      | 有行 → 进历史 `REKEY` 后删除                                                              |
| `(r, active, 正文)`                          | `(r, active)`   | `mode = SYNCED`，值 = 正文，`vrev = r`（本机已是这一版时不动）                            |
| `(r, deleted)`                               | `(r, deleted)`  | 有行 → 进历史 `REKEY` 后删除                                                              |
| `(r, detached)`                              | `(r, detached)` | 有行 → 保留为私有副本，`mode = DETACHED`（原来是 `SYNCED` 时 `vrev` 不变）；没有行 → 不建 |

- **基准是新空间里已认证的状态**：新空间的文档只有持新空间 VK 的成员能写，而成员只有三种来源：发起方的建锚（BV）、核对码批准、恢复码加入，都经用户确认。所以基准 = BV ∪ 已重新加入的保留电脑的自有写入 ∪ 撤销之后的正常写入，没有放宽 ADR-020 §5.7 的边界；旧空间的文档一律不读。例（ADR-020 的 `v10`/`v20`/`v30`）：基准 `v10`，本机自有 `v20`，本机接受过别人的 `v30` → 选 `v20` 并上传，`v30` 进历史 `REKEY`（模型 `RKC`）。
- 只记最近一次自有写入就够：同一台电脑的 `vrev` 单调递增。
- `LOCAL` 条目（没有 `vault_sync` 行）不参与。

**跨空间加入**：加入完成时 `sync_space` 非空、不等于新空间，又没有对应的 `vault_rekey` 行（关闭同步后加入了别的空间、撤销期间选了关闭同步、本机被撤销后又加入等）→ 同一事务里全部脱离：`SYNCED` 改 `DETACHED`（`vrev` 不变），删除全部 `vault_sync` 行与 `vault_own_writes`，发件表 `PENDING` 的改 `VOID`。这样旧空间的高水位不会挡住新空间的较低版本，旧空间的状态也不会被当成新空间已接受的状态补发（r6 评审 R6-P1-06）。之后新空间里同 ID 的条目按 `apply` 正常接收（没有 `vault_sync` 行视为 −∞），`DETACHED` 未改过的直接换成同步值。

### 6.6 恢复码与纪元（II）

同一个空间里，纪元只在「更换恢复码」时变（ADR-020 §5.8）。改清单恢复字段的操作都记在 `vault_epoch_change`（`kind` 区分）：**首次生成**（`CREATE`）与**补输入**（`INPUT`）不换纪元，共用一套步骤；**更换**（`CHANGE`）同空间换纪元。全部共用 §6.0 的判定前提与下面三条规则：

- **云端裁决**：清单 `v/m` 的 CAS 是唯一的提交点。CAS 没有明确成功（超时、响应丢失、409、本机提交步骤之前崩溃）时，一律做下面的「判定」= §6.0 的 `observe(v/m)` 加各自的判定表，§6.0.4 的前提照样成立：`Absent`、`Unknown` 只等待，不放弃、不删钥匙。
- **钥匙沿用**：本次操作登记的准备钥匙（`vault_epoch_change` 的 `vk_fp`、`rauth_fp`）一直沿用到本次操作被判定为提交或放弃，重试不换新钥匙（§3.2「登记先于发布」；换空间与建锚、加入的登记见 §6.5、§6.4）。
- **放弃**：一个写事务删除 `vault_epoch_change` 行、把带本次 `cid` 的发件记录改 `VOID`；提交后从 keyring 删除**只被这一行登记、且不被 `vault_meta` 引用**的钥匙（按指纹判断，所以在用的 VK 与 `K_rauth` 不会被删）。已上传的本次文档成了孤儿，按「更换」第 5 步同样的条件删除（尽力）。

**更换恢复码**（`CHANGE`；USER，`sstate = ACTIVE`，已有恢复码）。`vault_epoch_change` 行只在结果未定时存在：`PREPARED`（占位结果未知）→ `CLAIMED`（占位已确认）；切换确认成功的那个事务直接采用并删行。

```text
0  R' ← 随机；显示恢复码（§4.8），用户输入最后一组确认已抄下；派生 rsk'、rpk'、K_rauth'(S)
   observe(v/m) 为 CURRENT（INUSE）且 next = null，本机没有 vault_approvals 行；否则 VAULT_RECOVERY_CHANGE_BUSY 或稍后再试（还没有持久状态）
   t = ehi + 1；VK_t ← 随机；cid ← 16 随机字节
1  落盘：keyring 加入 vk(S, t) 与 rauth(S, rv + 1)（未被引用，§3.2）
   一个写事务（登记）：先按接收清单吸收第 0 步读到的清单（R-ACK）；
     vault_epoch_change ← (CHANGE, cid, S, from_e = e, to_e = t, rv + 1, rpk', fp(VK_t), fp(K_rauth'), PREPARED)；
     vault_outbox ← 给清单里每个成员（含自己）的 v/w/<t>/<vdid>，与 v/r/<t>.<rv+1>（带 mac），cid = 本次
     （带 cid 的文档在 step = CLAIMED 之前不上传）；gen + 1
   内存里的 R'、rsk' 清零
2  占位：CAS 写 v/m（外层仍是 e）：要求云端 e = from_e、ehi = t − 1、rv = 原 rv、next = null；
   写入 next = {at, by: 自己, cid, e: t, rv: rv + 1}，ehi = t，ver + 1
   成功 → 一个写事务：step = CLAIMED，同时吸收写入的这份清单（manifest_ver = 它的 ver，R-ACK）
   其余（包括 409）→ 判定
3  发布钥匙：上传本次的封装（CAS 0；409 且字节不同 → 有人在本次占下的纪元号下写了东西：完整性错误，
   停在这里记 VAULT_INTEGRITY 并等待，钥匙不删；出口：重置 recovery_op）；重读 v/m，成员若多于已封装的，补写
4  切换：CAS 写 v/m：要求云端 next.cid = 本次；新清单外层 e = t、用 K_meta(t) 加密；
   内层 ver + 1，rpk = rpk'，rv = rv + 1，rauth = K_rauth'(S)，next = null，ehi = t，成员与撤销记录照抄云端
   成功 → 一个写事务完成「采用新纪元」第 b 步（发起方写法：钥匙用登记的 VK_t），同一事务删除 vault_epoch_change 行
   其余（包括 409）→ 判定
5  BODY_GC 之后：以列举到的修订号条件删除 v/w/<from_e>/…、v/r/<from_e>.…（尽力）
```

**判定（`CHANGE`）**：宿主启动时有这一行，或第 2、4 步的 CAS 没有明确成功时执行。`ctx` 是 §6.0.1 的 `ACTIVE` 行，登记钥匙 = VK_t。同一个 `(S, t)` 下可能同时有本次的 VK_t 与获胜方的 VK，keyring 按指纹区分（§3.2）。

| #   | `observe(v/m)`                                                                               | 本机 `step` | 结论                                                     | 动作                                                              |
| --- | -------------------------------------------------------------------------------------------- | ----------- | -------------------------------------------------------- | ----------------------------------------------------------------- |
| C1  | `CURRENT`，`next.cid` 是本次                                                                 | 任意        | 占位有效                                                 | `PREPARED` → 一个写事务记 `CLAIMED` 并吸收这份清单；从第 3 步继续 |
| C2  | `CURRENT`，`next = null`，`ehi = t − 1`，`rv` 未变                                           | `PREPARED`  | 还没占到                                                 | 重做第 2 步                                                       |
| C3  | `CURRENT`，其余（`next` 是别人的，或被取消；`ehi ≥ t` 而 `next` 不是本次）                   | 任意        | 占位已失去。不可逆：取消与别人的占位都不会变回本次       | 放弃                                                              |
| C4  | `ADVANCED`，`OPKEY`（登记的 VK_t 认证），外层 `e = t`，`rpk` 是本次的                        | 任意        | **本次已提交**（含切换成功但响应丢失、之后又被合法推进） | 采用（发起方写法），删行。**不得**放弃                            |
| C5  | `ADVANCED`，`WRAP`，且 `step = PREPARED` 或外层 `e > t`                                      | 任意        | 别人的纪元：竞争失败（从未确认占到），或之后又换过纪元   | 放弃本次（按指纹只删本次准备的钥匙），再用受信封装采用            |
| C6  | `ADVANCED`，`WRAP`，`step = CLAIMED` 而外层 `e ≤ t`；或 `OPKEY` 而外层 `e`、`rpk` 不是本次的 | —           | 与已确认的占位矛盾，不该出现                             | 等待并标 `VAULT_INTEGRITY`，钥匙不删；出口：重置 `recovery_op`    |
| C7  | `Absent`、`Unknown`、`STALE`                                                                 | 任意        | 不能确定                                                 | 等待（`VAULT_EPOCH_PENDING`），钥匙不删；出口：重置 `recovery_op` |

- **为什么旧清单不能误判 C3**（r6 评审 R6-P1-05）：登记事务吸收了第 0 步那份清单，占位确认的事务又吸收了占位写入的那份，所以本机高水位不低于它确认过的任何一次写入。早于这些写入的清单（中继回放、读到旧副本）一律是 `STALE`，落到 C7。模型 `CHG1R` 让每次读都可以返回任意一份历史清单，验证了这一点。
- **`ADVANCED` 按认证来源分开**（r6 评审 R6-P1-04）：VK_t 只有本机和收到本次封装的成员有，而外层 `e = t` 的清单只能由本次的切换 CAS 写出、或由采用了本次纪元的成员推进，所以 C4 就是提交证明。`WRAP` 认证的是别人的 VK。`step = PREPARED` 说明本机从未确认占到，所以 C5 安全；`e > t` 说明不论本次是否提交过，成员都已在更新的纪元，VK_t 不再被需要。
- **两台同时更换**：都读到 `ehi = k`、都选 `t = k + 1`，占位 CAS 只有一个成功。失败的一方：获胜方还没切换时落到 C3，已经切换时落到 C5；它的封装从未上传（`step = CLAIMED` 之前不上传），所以 `v/w/<t>/…` 与 `v/r/<t>.…` 只由占位成功的那次操作写出（模型 `CHG2`）。
- **占位期间**：其他成员不批准新电脑、不接受恢复码加入（`VAULT_RECOVERY_CHANGE_BUSY`），所以第 3～4 步之间成员集合不变；第 3 步的重读只兜住占位之前刚合并进来的成员。
- **取消占位**（USER，任一成员）：占位满 `CHANGE_CLAIM_TTL`（`next.at` 起，按本机时钟）之后**允许**用户手动取消；没人取消就一直占着（`VAULT_RECOVERY_CHANGE_PENDING`）。界面显示发起电脑与时间并要求确认 → CAS 写 `v/m`：要求 `next.cid` 不变，`next = null`，`ehi` 不变；成功 → R-ACK。发起方以后醒来落到 C3。使用记录 `RECOVERY_CHANGE_CANCEL`。

**首次生成恢复码**（`CREATE`；USER，`sstate = ACTIVE`，清单 `rv = 0`）与**补输入恢复码**（`INPUT`；USER，`rauth_pending = 1`）：两者都只改清单的恢复认证字段、不换纪元，共用一套步骤与判定。「目标」= 本次要写进清单的 `(rpk, rv, rauth)`：`CREATE` 是 `(rpk(R), 1, K_rauth(S))`；`INPUT` 是 `(清单现有的 rpk, 清单现有的 rv, K_rauth(S))`。`vault_epoch_change` 行只有 `PREPARED` 一步：清单 CAS 确认成功的那个事务直接提交并删行。

```text
0  解析或生成 R（CREATE：R ← 随机，显示恢复码，用户输入最后一组确认；INPUT：解析用户输入的恢复码）；派生 rsk、rpk(R)、K_rauth(S)
   observe(v/m) 为 CURRENT（INUSE），且：
     CREATE：rv = 0、next = null；INPUT：rauth = null、next = null、rpk(R) = 清单的 rpk（不等 → VAULT_RECOVERY_CODE_MISMATCH）
   不满足 → VAULT_RECOVERY_CHANGE_BUSY；Absent / Unknown → 稍后再试（这一步还没有持久状态）
1  落盘：keyring 加入 rauth(S, 目标 rv)
   一个写事务（登记）：先吸收第 0 步读到的清单；vault_epoch_change ← (kind, cid, S, from_e = to_e = 在用纪元 e, 目标 rv, 目标 rpk,
     vk_fp = NULL, fp(K_rauth), PREPARED)；vault_outbox ← v/r/<e>.<目标 rv>（用在用的 VK_e 与目标 rpk 封装，带 mac），cid = 本次
     （提交之前不上传）；gen + 1
   R、rsk 只留在这次界面会话的内存里（第 3 步核对用），会话结束即清零；从不落盘
2  CAS 写 v/m：要求云端 e、rv、rpk 与第 0 步读到的相同，rauth = null（CREATE 还要求 rv = 0），next = null；写入目标，ver + 1
   成功 → 提交（一个写事务）：吸收写入的清单（rpk、rv、rauth_fp、rauth_pending = 0、manifest_ver），重做本机 LK 封装，
     删除 vault_epoch_change 行，本次的 v/r 发件改为普通发件（cid 置空）；gen + 1
   其余（包括 409）→ 判定
3  上传 v/r/<e>.<目标 rv>（普通发件，CAS 0）：成功 → 一个写事务记 recovery_checked_json = {S, e, 目标 rv, vk_fp, 那份 v/r 的摘要}；
   409 → 「恢复封装冲突」；内存里还有 R 时，冲突之后再做一次「核对恢复码」的第 2～4 步；清零 R、rsk
```

**判定（`CREATE` / `INPUT`）**，`ctx` 是 §6.0.1 的 `ACTIVE` 行：

| #   | `observe(v/m)`                                                                                          | 结论                                          | 动作                                              |
| --- | ------------------------------------------------------------------------------------------------------- | --------------------------------------------- | ------------------------------------------------- |
| K1  | `CURRENT`，清单的 `rauth`、`rpk` 等于目标                                                               | **本次已提交**（之后 `ver` 被合法推进也一样） | 第 2 步的「提交」事务（吸收读到的这份清单）       |
| K2  | `CURRENT`，还没写入目标（`CREATE`：`rv = 0`；`INPUT`：`rauth = null` 且 `rpk` 等于目标），`next = null` | 还没提交                                      | 重做第 2 步                                       |
| K3  | `CURRENT`，同上但 `next` 非空                                                                           | 有换纪元占位                                  | 等待（占位切换后落到 K5，被取消后落到 K2）        |
| K4  | `CURRENT`，其余（`rpk` 不是目标，或 `rauth` 是别的钥匙）                                                | 本次没有生效（别人先生成，或恢复码已被更换）  | 放弃：只删本次登记的 `K_rauth`；本操作从不登记 VK |
| K5  | `ADVANCED`（`WRAP`）                                                                                    | 之后换过纪元                                  | 放弃本次，再采用新纪元                            |
| K6  | `Absent`、`Unknown`、`STALE`                                                                            | 不能确定                                      | 等待，钥匙不删；出口：重置 `recovery_op`          |

两台用同一个恢复码同时 `INPUT`：`K_rauth(S)` 由 R 与 S 确定，两边的目标相同，先到的写入，后到的落到 K1。两台同时 `CREATE`：只有一个 CAS 成功，另一台落到 K4（模型 `CRT`）。

- **不会留下「清单说有恢复码、云端却没有恢复封装」的终态**：提交事务把 `v/r` 放进普通发件表，每次启动都会补传；发起方永远不回来时，由下面的「补写恢复封装」兜底。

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

**用恢复码加入**（新电脑，已加入同步空间 S；`join_json.via = RECOVERY`）：

```text
1  sync::require_level(2)（§5.5）；解析恢复码 → R；派生 rsk、K_rauth(S)
   读 v/m 的外层 e（只用来决定列哪个前缀，未认证，不改任何状态）；以字面前缀 <D>/v/r/<e>. 列举（§4.5）
   对每一份：先验 mac，再用 rsk 解出候选 VK；用候选 VK 认证 v/m（此时还没有任何本机上下文，认证只靠这把 VK）：
     认证通过，rpk = rpk(R)，rv 与这份封装一致，next = null → 选定这把 VK_e、这份清单 M 与这份 v/r
     认证通过但 next 非空 → VAULT_RECOVERY_CHANGE_BUSY，稍后再试
   都不成 → VAULT_RECOVERY_NOT_FOUND（读不到时是「稍后再试」）；这一步还没有任何持久状态
   界面列出 M 的成员（名字）与纪元，请用户确认
2  生成身份（若没有）；VK_e、K_rauth(S) 落盘
   登记（一个写事务，在发布任何东西之前）：sstate = JOINING，space_id = S，vk_fp，rauth_fp，
     join_json = {via: RECOVERY, e: M 的外层 e, ver: M.ver, trust: M.members 的 {id, pk}, rv: M.rv,
                  rdoc: 选定那份 v/r 外层明文的 SHA-256}；gen + 1
   ——用户刚确认过的这份已认证清单，就是判定的信任依据与高水位；核对证据也在这里落盘，以后不靠重读
   清零 R、rsk
3  CAS 合并清单加入自己（by = null，via = recovery）；成功 → R-ACK（join_json.ver = 写入的 ver）
4  判定（§6.0.5「恢复码加入」）；完成时 recovery_checked_json 取 join_json 的 rv 与 rdoc（§6.4）
```

- 「`CURRENT` 不在 `members` 且 `next = null`」重做第 3 步；`next` 非空等待（换纪元占位期间不接受恢复码加入）。
- 加入途中别的成员更换了恢复码：本机若已合并进成员，换码方会给本机写封装，`trust` 里有它，判定落到「`ADVANCED` 完成并采用」；本机若还没合并进去，旧恢复码已经作废，停在等待并提示「恢复码可能已被更换」，出口是重置 `join` 后用新恢复码重来（模型 `RECJ`）。
- 完成时记下的核对证据属于 `(S, M.e, M.rv)`；完成时已采用了更新的纪元，它按「核对恢复码」的规则自然失效。

**采用新纪元**（任一成员；读到外层 `e` 大于在用纪元的 `v/m`、`v/i`，或更换的发起方第 4 步切换成功）：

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
     vault_approvals 里 e < t 的行删除（§6.4「批准登记的生命周期」）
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
     vault_meta ← (sstate = OFF, space_id、epoch、join_json、rpk、rv、vk_fp、rauth_fp、lk_rotate_rv、recovery_checked_json = NULL,
                   manifest_ver = 0, rauth_pending = 0, gen + 1，sync_space 保留；lk_wrap_json 保留：它封装的就是这一版 LK，用同一个恢复码仍能打开以后的备份)
     清空 vault_devices、vault_own_writes、vault_outbox、vault_rekey、vault_rekey_items、vault_epoch_change、vault_approvals、
          vault_purge_tasks、vault_body_gc（都属于原来那台电脑的身份与空间成员资格）
     SYNCED 条目改 DETACHED；vault_sync 保留（I5，以后重新加入时仍是回放防线）
     使用记录 BACKUP_OPEN
```

- 第 2 步之后、第 3 步提交之前崩溃：库仍引用旧的同步钥匙，启动检查（§3.2）报 `VAULT_UNAVAILABLE`，界面仍提示「用恢复码打开」；再做一次，第 2 步写出同样的 keyring，结果相同。
- 提交之后退出再打开：`sstate = OFF` 只要求 `lk_active` 在 keyring 里（§3.2 的表），本机值照常可用。重新加入走 §6.4 的「加入」或上表的「用恢复码加入」（生成新身份）。

**LK 封装的重做条件**（任一发生就重做，ADR-020 §5.8）：空间变化、拿到当前空间的 `K_rauth`、`lk_active` 变化、`rv` 变化。重做写在引起它的那个事务里（§4.4 的轮换事务、`CREATE` / `INPUT` 第 2 步的提交事务、接收清单的事务）；采用新纪元引起的重做由「待轮换 LK」的轮换事务完成。`rauth_pending = 1` 期间不能重做：轮换 LK 或批准新电脑时界面提示「先输入恢复码，否则之后的备份暂不能用恢复码打开」；`lk_wrap_json` 保留旧的（只对 `lk_ver` 未变的备份有效）。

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
  - **程序路径**（用户 2026-12-11 拍板放宽，ADR-020 §3.2）：允许空格与 `(` `)`；不得含 `"` `%` `!` `^` `&` `|` `<` `>` `,` `;` `=`，也不得含控制字符（U+0000～U+001F 与 U+007F，含换行、制表符、NUL）。检查对象是程序解析之后的绝对路径（`GetFullPathNameW` 的结果），逐个 UTF-16 码元检查；不合格 → `SECRET_COMMAND_INVALID`（`reason = BATCH_PATH`），`fix`：把脚本放到路径不含这些字符的位置，或改用 `.exe`。例：`C:\Program Files\nodejs\pnpm.cmd`、`C:\Program Files (x86)\…\x.cmd` 接受；`C:\100%\x.cmd`、`C:\a&b\x.cmd` 拒绝。
  - **怎样引号化**：程序路径原样放进一对 `"` 里，不转义、不加 `^`，命令行就是上面的 `cmd.exe /d /s /c ""<program>" <参数…>"`。`/s` 必须有：cmd 只去掉 `/c` 之后字符串的第一个和最后一个 `"`，剩下的 `"<program>" <参数…>` 照普通命令解析，程序路径是第一个带引号的记号。要求 `/s` 是为了始终采用这一条剥离规则、不依赖 cmd 的旧保留条件（整个字符串恰好两个引号、引号之间没有 `&` `<` `>` `(` `)` `@` `^` `|` 之类的字符、至少有一个空白、引号里是可执行文件，才保留引号）；这里的格式有四个引号，不带 `/s` 本来也不满足那些条件，与路径里有没有括号无关（WI-03 批处理复核 P3-01 更正）。
  - **为什么允许空格与括号**：在引号里，空格不分隔记号，`(` `)` 不是分组（`&` `|` `<` `>` `^` 在引号里也没有特殊含义）。ADR 担心的参数边界问题来自 `cmd_quote` 给参数加引号时不处理结尾反斜杠、再经 `%*` 转发给按 CRT 规则解析的程序；程序路径是脚本的 `%0`，**不在 `%*` 里**，`%*` 的内容与放宽前完全相同（参数仍是裸参数、不允许追加）。这是 r1 评审接受放宽时的结论：「原先 `%*` 参数转发问题不能直接套到被引用的程序路径上」。
  - **为什么其余字符仍拒绝**（WI-03 批处理复核 P3-02：区分必要限制与保守限制；正确的引号构造本身是允许空格与括号的必要条件）：
    - 必要限制：`%` 在 cmd 第一阶段展开，不看引号；`!` 在延迟展开打开时（注册表 `DelayedExpansion` 可以全局打开，`/d` 只跳过 AutoRun）同样不看引号；`"` 会提前结束引号（NTFS 文件名本来也不能含它）。
    - 保守限制（在配对正确的引号里无害，按 r1 的既定策略继续拒绝，不再放宽）：`&` `|` `<` `>` `^`（引号一旦出错就成了命令分隔、管道、重定向与转义；`|` `<` `>` 本来也进不了文件名）；`,` `;` `=`（cmd 在引号外的分隔符）；控制字符（其中换行等会截断或拆开命令行，其余一并拒绝）。
  - **特殊路径的支持边界**（WI-03 批处理复核 P2-02；保存时就定，存的字符串计入 `def_digest`，运行时不改写、不重新搜索）：

    | 路径                                     | 处置                                                                                                                      |
    | ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
    | 盘符开头的普通绝对路径（`C:\…`）         | 支持                                                                                                                      |
    | 尾随的 `.` 与空格                        | 规范化后支持：`GetFullPathNameW` 去掉它们，保存与摘要用去掉之后的值                                                       |
    | 8.3 短名                                 | 直接启动（`.exe` `.com`）照存；批处理拒绝（`BATCH_PATH`）：保存值须等于 `GetLongPathNameW` 的结果，才能与 `%~f0` 逐字比较 |
    | UNC（`\\server\share\…`）                | 拒绝（`INVALID_PROGRAM`）：网络位置的文件随时可被别人替换，也不在本机验收范围内                                           |
    | 设备命名空间与扩展路径（`\\?\`、`\\.\`） | 拒绝（`INVALID_PROGRAM`）：`GetFullPathNameW`、文件存在检查与 cmd 加载批处理不是同一套语义                                |
    | 备用数据流（盘符之后再出现 `:`）         | 拒绝（`INVALID_PROGRAM`）：不是支持的程序对象                                                                             |

    `%~f0` 的比较口径：受控验收脚本打印的 `%~f0` 与保存的程序路径逐字相等，只证明 cmd 用的是保存的那条路径、没有按 PATH 重新搜索、引号边界没有截断；**不**证明文件身份（内容可以被同路径替换，ADR-020 不防 2）。

  - 脚本自己怎样使用 `%0`、`%~dp0`（例如在 `if (…)` 块里不加引号地展开带 `)` 的路径）属于受信代码边界（ADR-020 不防 2），不在校验范围。
  - 验收（WI-03）：
    - 接受：在临时目录下建 `with space\`、`paren(x)\`、`Program Files (x86)\a b\` 三个目录（只有空格、只有括号、两者都有），各放一个 `echoargs.cmd`（内容：打印 `%~f0`，再 `"<argv 打印器>.exe" %*`）；授权的固定参数覆盖裸参数字符集的全部字符。比较目标程序**实际收到的参数数组**与授权的固定参数逐项相同，`%~f0` 等于保存的程序路径，命令行字符串等于上面的格式。机器上有 `C:\Program Files\nodejs\pnpm.cmd` 时再跑一次 `pnpm --version`。
    - 拒绝（保存时，`reason = BATCH_PATH`，不起进程）：路径里有 `%`（例 `100%`）、`!`、`^`、`&`、`,`、`;`、`=` 的真实目录；括号与 `&` 同时出现（例 `a) & calc (b`）。`"` `|` `<` `>` 与控制字符建不出文件名，用校验器的单元测试直接喂字符串。
    - 不变：带空格或括号的路径下，`allow_extra_args = 1`、非裸参数照旧被拒（`BATCH_ARG`）；`interpreter` 仍是保存时的 `cmd.exe` 绝对路径。
    - 补充矩阵（WI-03 批处理复核 P2-01）：`.bat` 与 `.cmd` 两类；目录名与文件名各覆盖含空格、只有左括号、只有右括号、成对括号；零个、多个参数，以及末尾带反斜杠的裸参数，逐项比较参数个数与内容。运行时给了追加参数 → `INVALID_ARGUMENT`（`reason = EXTRA_ARGS_NOT_ALLOWED`），与保存时的 `BATCH_ARG` 分开断言；改 `ComSpec` 不改变实际解释器；保存失败时不写授权、不起进程。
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

| 对象                                                                                        | 规则                                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `vault_item_history`                                                                        | 删 `pinned = 0` 且早于 `HISTORY_KEEP` 的；然后 `pinned = 0` 的 `bytes` 之和仍超过 `HISTORY_BYTES_MAX` 时按 `created_at` 从旧到新删到不超过。同一事务调用 E5 的 `sync_on_history_delete`（第 II 部分在这里删除 `history_id` 引用这些行的自有写入记录，ADR-020 §5.7、不承诺 10；阶段 A 为空）。`pinned = 1` 的不删，总量超限时设置页提示 |
| 墓碑与脱离标记（没有 `vault_items` 行、`s ∈ {deleted, detached}` 的 `vault_sync` 行）（II） | 数量超过 `TOMB_SOFT_MAX` 时，取 `updated_at` 早于 `TOMB_PURGE_AGE` 的，从最旧起，取到数量会降到不超过为止，按下面的「墓碑清理」处理；没有可清的就全部保留、设置页提示                                                                                                                                                                  |
| `vault_requests`                                                                            | `PENDING` 满 `REQUEST_TTL` → `EXPIRED`；终态满 30 天删除                                                                                                                                                                                                                                                                               |
| `vault_runs`                                                                                | 终态且 `dir_state ∈ {NONE, REMOVED}` 满 30 天删除；项目已永久删除的（§3.3），`dir_state` 变成 `REMOVED` 后立即删除；`REMOVE_FAILED` 重试删除目录                                                                                                                                                                                       |
| `vault_audit`                                                                               | 早于 `AUDIT_KEEP` 或超过 20,000 条的最旧部分删除                                                                                                                                                                                                                                                                                       |
| 云端旧正文（II）                                                                            | §6.3 的回收队列（`vault_body_gc`），满 `BODY_GC` 删除                                                                                                                                                                                                                                                                                  |
| 匹配器旧值                                                                                  | 内存里满 `GUARD_OLD_KEEP` 移除，触发重建                                                                                                                                                                                                                                                                                               |

**墓碑清理**（II，R1-P1-08）。云端删除只针对「仍是本机要清的那一份」，先云端、后本机：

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

**动作**：`ITEM_CREATE`、`ITEM_UPDATE`、`ITEM_DELETE`、`ITEM_SYNC_ON`、`ITEM_DETACH`、`ITEM_RESYNC`、`ITEM_IMPORT`、`ITEM_EXPORT`、`ITEM_SAVE_FILE`、`ITEM_REVEAL`、`ITEM_COPY`、`GRANT_SAVE`、`GRANT_REVOKE`、`REQUEST_CREATE`、`REQUEST_APPROVE`、`REQUEST_REJECT`、`RUN_CONFIRM_ASKED`、`RUN_CONFIRMED`、`RUN_DENIED`、`RUN_START`、`RUN_END`、`DEVICE_APPROVE`、`DEVICE_JOIN`、`RECOVERY_CREATE`、`RECOVERY_CHANGE`、`RECOVERY_CHANGE_CANCEL`、`RECOVERY_VERIFY`、`RECOVERY_REPAIR`、`SYNC_RESET`、`ITEM_REPAIR`、`RECOVERY_INPUT`、`RECOVERY_JOIN`、`BACKUP_OPEN`、`LK_ROTATE`、`REKEY`、`SYNC_OFF`。`result` = `OK`、`REFUSED:<错误码>` 或 `FAILED:<fail_reason>`。其中 `ITEM_SYNC_ON`、`ITEM_DETACH`、`ITEM_RESYNC`、`ITEM_REPAIR`、`DEVICE_*`、`RECOVERY_*`、`SYNC_*`、`BACKUP_OPEN`、`REKEY` 属于第 II 部分（§0.1 E8）。

**允许字段**：密钥库服务产生的错误 `details`、幂等回执、日志行、使用记录，只能含这些类型的值：ID（ULID、`vdid`、`jid`）、条目名、授权名、状态与原因的枚举值、计数与字节数、错误码、时间。实现上全部经过一个只接受这些类型的结构（WI-02），不接受任意字符串；守卫⑤：每个错误分支、每种回执，用含哨兵字符串的输入（值、参数、理由、普通环境变量值）触发，断言输出里没有哨兵。

## 7. 错误码目录

### 7.1 Agent 可见（`domain/src/error.rs`，写法同现有表 `代码 => HTTP, 可重试, fix 种类`）

| 代码                               | 定义                  | 何时                                                                 | `details`（只用 §6.14 的允许字段）                                                                                                                                                                              |
| ---------------------------------- | --------------------- | -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SECRET_COMMAND_NOT_GRANTED`（新） | `409, false, Call`    | 授权不存在或 §5.2 第 1～4 条不满足                                   | `reason`：`NONE` / `REVOKED` / `NEEDS_APPROVAL` / `EXPIRED` / `SESSION` / `PENDING`（已有同名申请待批准）；`command`。`NONE` 时 `fix` 是一次可直接执行的 `atm_secret(op:"request", …)`；其余 `fix` 为 `AskUser` |
| `SECRET_COMMAND_INVALID`（新）     | `409, false, AskUser` | 程序或解释器不在、扩展名不对、工作目录不合法、批处理路径或参数不合格 | `reason`：`INVALID_PROGRAM` / `UNSUPPORTED_EXTENSION` / `CWD` / `BATCH_ARG` / `BATCH_PATH`                                                                                                                      |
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

| 代码                                 | 定义                  | 何时                                                                               |
| ------------------------------------ | --------------------- | ---------------------------------------------------------------------------------- |
| `VAULT_NAME_TAKEN`                   | `409, false, AskUser` | 本机已有同名的未删除条目                                                           |
| `VAULT_ITEMS_FULL`                   | `409, false, AskUser` | 达到 `ITEMS_LOCAL_MAX`                                                             |
| `VAULT_ITEM_TOO_LARGE`               | `422, false, AskUser` | 超过 `ENV_MAX` / `FILE_MAX` / `NOTE_MAX`，或 `env` 值含 NUL、不是 UTF-8            |
| `VAULT_SYNC_QUOTA`（II）             | `409, false, AskUser` | 设为同步会超过 `SYNC_ITEMS_MAX` 或 `SYNC_BYTES_MAX`（`reason`：`ITEMS` / `BYTES`） |
| `VAULT_AUDIT_UNAVAILABLE`            | `503, true, Wait`     | 使用记录写不进去，拒绝显示、复制、导出、运行                                       |
| `VAULT_CLIPBOARD_UNAVAILABLE`        | `503, true, Wait`     | 剪贴板格式设置失败（§6.12）                                                        |
| `VAULT_EXPORT_PATH_REFUSED`          | `422, false, AskUser` | 导出目标在项目路径之内或已存在                                                     |
| `VAULT_RECOVERY_CODE_INVALID`（II）  | `422, false, AskUser` | 恢复码格式或校验位不对                                                             |
| `VAULT_RECOVERY_CODE_MISMATCH`（II） | `422, false, AskUser` | 补输入的恢复码与清单里的恢复公钥不符                                               |
| `VAULT_RECOVERY_STATE_CHANGED`（II） | `409, false, AskUser` | 修复恢复封装时，清单或那份封装与核对时看到的不同（§6.6），重新核对                 |
| `VAULT_RECOVERY_NOT_FOUND`（II）     | `404, false, AskUser` | 当前空间里没有这个恢复码能验过的封装                                               |
| `VAULT_JOIN_EXPIRED`（II）           | `409, false, AskUser` | 加入申请超过 `JOIN_TTL`                                                            |
| `VAULT_JOIN_CHANGED`（II）           | `409, false, AskUser` | 批准时重读的申请与显示时不同（§6.4）                                               |
| `VAULT_RECOVERY_CHANGE_BUSY`（II）   | `409, true, Wait`     | 清单上有进行中的换纪元占位，或生成/更换恢复码的清单 CAS 输给了另一台电脑（§6.6）   |
| `VAULT_LEVEL_INCOMPATIBLE`（II）     | `409, false, AskUser` | 有电脑不支持 `vault1`（§5.5 同步等级）                                             |
| `VERSION_CONFLICT`                   | 现有                  | 用户路由带的 `version` 已过期（§8.3）                                              |

### 7.3 状态（设置页与托盘；`GET /api/v1/vault/status`，User）

| 状态                                  | 含义                                                                                                               |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `VAULT_OK`                            | 正常                                                                                                               |
| `VAULT_OFF`（II）                     | 未打开密钥库同步（本机部分照常）                                                                                   |
| `VAULT_UNAVAILABLE`                   | DPAPI 不可用或 keyring 解不开；界面提供「用恢复码打开」（这个入口属于第 II 部分，阶段 A 只提示不可用）             |
| `VAULT_JOIN_PENDING`（II）            | 正在等别的电脑批准                                                                                                 |
| `VAULT_REKEYING`（II）                | 撤销换空间中：发起方等新空间建好；保留方请在本机「加入新空间」（经核对码或恢复码），完成时重建                     |
| `VAULT_RECOVERY_INPUT_NEEDED`（II）   | `rauth_pending = 1`，列出此期间轮换过 LK 或新加入的电脑                                                            |
| `VAULT_GUARD_PARTIAL`                 | 写入防线只覆盖了部分条目（N / M）                                                                                  |
| `VAULT_GUARD_OFF`                     | 密钥库不可用，写入防线未生效                                                                                       |
| `VAULT_HISTORY_PINNED_OVER`（II）     | 换钥期间被引用的历史超过 `HISTORY_BYTES_MAX`                                                                       |
| `VAULT_TOMBS_OVER`（II）              | 墓碑超过软上限且没有可清的                                                                                         |
| `VAULT_RUN_DIRS_LEFT`                 | 有删不掉的运行临时目录（列出路径）                                                                                 |
| `VAULT_STALE_RECOVERY_CODE`（II）     | 有电脑在用已更换的恢复码（在旧纪元写入，被丢弃）                                                                   |
| `VAULT_INTEGRITY`（II）               | 收到同 `vrev` 不同正文、在用纪元的文档认证失败等完整性异常（诊断；损坏的指针列出条目名，可「用本机版本修复云端」） |
| `VAULT_UPGRADE_NEEDED`（II）          | 读到不兼容的密钥库文档（§4.5.1），列出受影响的条目数                                                               |
| `VAULT_EPOCH_PENDING`（II）           | 清单已到新纪元，还没拿到给本机的封装（§6.6）                                                                       |
| `VAULT_RECOVERY_CHANGE_PENDING`（II） | 清单上有换纪元占位；占位满 `CHANGE_CLAIM_TTL` 后提供「取消」（不会自动取消）                                       |
| `VAULT_LK_ROTATE_PENDING`（II）       | 采用新纪元后本机的 LK 轮换还没做完（§6.6「待轮换 LK」）；做完之前本机不算换码完成                                  |
| `VAULT_RECOVERY_UNVERIFIED`（II）     | 清单有恢复码，但这台电脑还没核对过恢复封装可用（§6.6「核对恢复码」）；只表示「未核对」，不表示有错                 |
| `VAULT_REOPEN_PENDING`（II）          | 重新打开同步时云端状态不能确定（§5.5），停用引用与钥匙都保留，等待重试或用户选择重置                               |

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

| 方法与路径                                                | 能力                   | 请求                                                                                                  | 响应                                                                                                                                                   |
| --------------------------------------------------------- | ---------------------- | ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `GET /status`                                             | `vault.read`           | —                                                                                                     | §7.3 的状态数组与计数（同步部分与 `gen` 经 E11，阶段 A 没有）                                                                                          |
| `GET /items`                                              | `vault.read`           | —                                                                                                     | `[{id, name, kind, size, binary, state, version, updatedAt, lastUsedAt}]`（`state` 是 §5.1 的状态名；`TOMB` 只计数，不列）                             |
| `POST /items`                                             | `vault.write`          | `{name, kind, value(值), note, sync}`（`sync = true` 经 E1；阶段 A 拒绝，`INVALID_ARGUMENT`）         | `{id, version}`                                                                                                                                        |
| `PATCH /items/:id`                                        | `vault.write`          | `{version, name?, value?(值), note?}`                                                                 | `{version}`                                                                                                                                            |
| `DELETE /items/:id?version`                               | `vault.write`          | —                                                                                                     | `{}`                                                                                                                                                   |
| `POST /items/:id/sync`（II）                              | `vault.write`          | `{version, op: "on" \| "off" \| "resync"}`                                                            | `{version, state}`                                                                                                                                     |
| `GET /items/:id/history`                                  | `vault.read`           | —                                                                                                     | `[{historyId, reason, vrev?, sourceSite?, createdAt}]`（`vrev`、`sourceSite` 阶段 A 恒为 `null`，E7）                                                  |
| `GET /history?deleted=1`                                  | `vault.read`           | —                                                                                                     | 有历史、但当前没有 `vault_items` 行的条目：`[{itemId, name, kind, lastReason, lastAt, tomb}]`（`tomb` 经 E9：有 `vault_sync` 行；阶段 A 恒为 `false`） |
| `POST /items/:id/history/:hid/restore`                    | `vault.write`          | `{version}`（当前有行）或 `{absent: true}`（当前没有行，§6.1 第 1 步要求仍然没有）                    | `{id, version}`：一次新的本机写入，结果见下表                                                                                                          |
| `POST /items/:id/reveal`                                  | `vault.reveal`         | —                                                                                                     | `{value(值), revealSeconds}`（§6.12 先记录后使用）                                                                                                     |
| `POST /items/:id/copy`                                    | `vault.reveal`         | —                                                                                                     | `{clearAfterSeconds}`                                                                                                                                  |
| `POST /items/:id/save-file`、`POST /items/export-env`     | `vault.reveal`         | `{ids}`（目标由宿主弹系统对话框）                                                                     | `{written, skipped: [条目名]}`                                                                                                                         |
| `POST /items/import-env/preview`                          | `vault.write`          | —（源文件由宿主弹对话框）                                                                             | `{token, entries: [{name, bytes, exists}]}`                                                                                                            |
| `POST /items/import-env/commit`                           | `vault.write`          | `{token, names}`                                                                                      | `{created, updated}`                                                                                                                                   |
| `POST /items/:id/repair`（II）                            | `vault.sync_configure` | `{revision}`（§6.3 损坏时看到的修订号）                                                               | `{}`                                                                                                                                                   |
| `GET /grants?project`、`GET /requests?project&state`      | `vault.read`           | —                                                                                                     | 授权（全部 §6.10 字段、`status`、`version`）；申请                                                                                                     |
| `POST /grants`                                            | `vault.grant`          | §6.10 的字段                                                                                          | `{id, version, defDigest}`（同时批准）                                                                                                                 |
| `PATCH /grants/:id`                                       | `vault.grant`          | `{version, …字段}`                                                                                    | `{version, defDigest}`（同时批准）                                                                                                                     |
| `POST /grants/:id/revoke`                                 | `vault.grant`          | `{version}`                                                                                           | `{}`                                                                                                                                                   |
| `POST /requests/:id/approve`                              | `vault.grant`          | `{edits?}`（用户改过的字段）                                                                          | `{grantId}`                                                                                                                                            |
| `POST /requests/:id/reject`                               | `vault.grant`          | —                                                                                                     | `{}`                                                                                                                                                   |
| `POST /runs/:id/confirm`                                  | `vault.grant`          | `{decision: "run" \| "deny", grantVersion}`                                                           | `{state}`（§6.7，授权版本变了 → `DENIED`）                                                                                                             |
| `GET /audit?cursor`                                       | `vault.read`           | —                                                                                                     | `{entries, next}`                                                                                                                                      |
| `POST /sync/enable`、`POST /sync/disable`（II）           | `vault.sync_configure` | —                                                                                                     | `{state}`                                                                                                                                              |
| `GET /sync/joins`（II）                                   | `vault.sync_configure` | —                                                                                                     | `[{jid, vdid, name, at}]`                                                                                                                              |
| `GET /sync/joins/:jid/sas`（II）                          | `vault.sync_configure` | —                                                                                                     | `{sas, pk}`                                                                                                                                            |
| `POST /sync/joins/:jid/approve`（II）                     | `vault.sync_configure` | `{pk}`（显示核对码时的公钥）                                                                          | `{}`（§6.4 重读不同 → `VAULT_JOIN_CHANGED`）                                                                                                           |
| `POST /sync/join/confirm`、`POST /sync/join/cancel`（II） | `vault.sync_configure` | `{sas}`（本机显示的）                                                                                 | `{state}`                                                                                                                                              |
| `POST /recovery/create`、`POST /recovery/change`（II）    | `vault.sync_configure` | 第一次：— → `{code(值), confirmToken}`；第二次：`{confirmToken, lastGroup}`                           | `{rv}`                                                                                                                                                 |
| `POST /recovery/input`、`POST /recovery/join`（II）       | `vault.sync_configure` | `{code(值)}`                                                                                          | `{state}`                                                                                                                                              |
| `POST /recovery/cancel-claim`（II）                       | `vault.sync_configure` | `{cid}`                                                                                               | `{}`                                                                                                                                                   |
| `POST /recovery/verify`（II）                             | `vault.sync_configure` | `{code(值)}`                                                                                          | `{result: "checked" \| "missing" \| "wrong_key" \| "damaged", observed: {space, e, rv, revision}}`（§6.6「核对恢复码」）                               |
| `POST /recovery/repair`（II）                             | `vault.sync_configure` | `{code(值), space, e, rv, revision}`（取自 verify 的 `observed`，用户点「用本机重写」后才调用）       | `{result: "checked"}`；前置条件变了 → `VAULT_RECOVERY_STATE_CHANGED`                                                                                   |
| `POST /sync/reset`（II）                                  | `vault.sync_configure` | `{scope, gen, jid?}`：`scope` 取 `reopen`、`join`、`recovery_op`、`approval`（它带 `jid`），见 §6.0.6 | `{state}`（§6.0.6；与当前状态不符 → `VERSION_CONFLICT`）                                                                                               |
| `POST /recovery/open-backup`（II）                        | `vault.sync_configure` | `{code(值)}`                                                                                          | `{state}`                                                                                                                                              |
| `POST /lk/rotate`                                         | `vault.write`          | —                                                                                                     | `{lkVer}`                                                                                                                                              |

**历史恢复的结果**（满足 §3.1 的 I1～I5；不删高水位，也不在同一个 `vrev` 下改墓碑状态）：

结果由 E10 决定：阶段 A 只有「有 / —」与「无 / 无」两行（都是本机写入，结果 `LOCAL`）；有 `vault_sync` 的各行属于第 II 部分。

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

机器可读的输入与期望值在仓库里：`apps/desktop/native/vault/tests/vectors/vectors.json`（`inputs` 与 `expected` 两部分，字段名与本节表格一一对应），独立验证入口是 `apps/desktop/native/vault/tests/vectors/verify.mjs`：

```text
node apps/desktop/native/vault/tests/vectors/verify.mjs            # 从 inputs 重算 48 个期望值并比对，另跑 4 项附加检查（3 项拒绝/不匹配、1 项 vrev 排序）；全部通过退出 0
node apps/desktop/native/vault/tests/vectors/verify.mjs <别的.json> # 用于验红：改动任一期望值必须退出 1
node apps/desktop/native/vault/tests/vectors/model.mjs             # 第 II 部分的状态机模型（§5.6）：场景全绿、旧规则验红；--list 列对照，--deep 加大崩溃与响应丢失次数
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

第 II 部分的判定以 `apps/desktop/native/vault/tests/vectors/model.mjs` 为准（§5.6）；下表的同步用例是它的手算摘录，与模型不一致时以模型为准。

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
| 换纪元         | 切换 CAS 成功、响应丢失（或成功后采用事务之前崩溃），本机仍是 `CLAIMED`                                  | 判定 C4：登记的 VK_t 认证了 `e = t` 的清单 → 本次已提交，采用；钥匙与封装都不删                                                          |
| 换纪元         | 发起方离线期间占位被取消，又有人完成了 `t + 1`                                                           | 判定为「之后又换过纪元」：只删本次准备的钥匙，走普通采用                                                                                 |
| 首次生成       | 清单 CAS 成功后崩溃，`step = PREPARED`、`v/r/<e>.1` 没传                                                 | 判定 K1：提交事务（吸收、删行、放行 `v/r`），之后补传恢复封装；在用 VK 不动                                                              |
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
| 撤销换空间     | 发起方建新空间的 `v/m` 成功、完成之前崩溃                                                                | 启动时 `JOINING`（`ANCHOR`）、登记的 `VK'_0` 在保留集合里不被删；读 `v/m` 用它认证 → 完成并重建                                          |
| 建锚           | `v/m` 创建成功、本机记 `ACTIVE` 之前崩溃                                                                 | 启动时 `JOINING`（`ANCHOR`）→ 读 `v/m` 用登记的 VK_0 认证通过 → 完成                                                                     |
| 关闭同步       | 关闭后启动                                                                                               | 停用引用指着的 VK 与 `K_rauth` 仍在 keyring；启动检查只要求 LK                                                                           |
| 关闭同步       | 关闭后重新打开，本机仍在 `members`、纪元没变                                                             | 直接回到 `ACTIVE`，不需要别的成员批准                                                                                                    |
| 历史恢复       | 关闭同步期间恢复一个墓碑条目的历史                                                                       | 新 ID 的 `LOCAL` 条目；原 ID 只剩墓碑（I3 成立）                                                                                         |
| 重新打开同步   | 关闭后重新打开，云端清单损坏（认证不过）                                                                 | 等待：`OFF`、停用引用与钥匙都保留，`VAULT_REOPEN_PENDING`；云端恢复正确后再试可直接回到 `ACTIVE`                                         |
| 重新打开同步   | `CURRENT` 清单里没有本机                                                                                 | 与「同空间清单只增不减成员」矛盾：等待并标 `VAULT_INTEGRITY`，引用与钥匙不动；本机真被撤销时表现为已离开机器空间（本机事实），那时才清理 |
| 建锚           | `v/m` 已存在但用 VK_0 认证不过                                                                           | 等待；用户重置 `join` 后才清掉 VK_0 的登记                                                                                               |
| 补输入         | 清单 CAS 成功后崩溃                                                                                      | 判定 K1：提交事务，之后补传恢复封装                                                                                                      |
| 用恢复码加入   | 合并清单后崩溃                                                                                           | 启动时 `JOINING`、`join_json.via = RECOVERY`，续做认证到本机在成员里 → `ACTIVE`                                                          |
| 核对恢复码     | 恢复封装 `mac` 正确但解出的不是在用 VK                                                                   | `verify` 返回 `wrong_key`；用户确认后 `repair` 条件删除再重写，记 `recovery_checked_json`                                                |
| 恢复封装冲突   | 只凭 `mac` 接受了别人补写的封装                                                                          | 设置页仍显示 `VAULT_RECOVERY_UNVERIFIED`，不显示「已核对」                                                                               |
| 重新打开同步   | 关闭后重新打开，云端是一份比停用的 `manifest_ver` 旧、但能认证的清单                                     | `STALE`：等待；不覆盖 `manifest_ver`、恢复字段，不清引用                                                                                 |
| 撤销换空间     | 保留方切面之后，被撤销的电脑（拿到了新配对码）往新空间写了 `v/w/0/<保留方>` 并抢建 `v/m`                 | 保留方不使用任何未经核对码或恢复码的封装，不受影响；发起方建锚落到「等待」，出口是重置 `join`（模型 `RKX`）                              |
| 撤销换空间     | 新空间基准 `v10`，保留方自有 `v20`，保留方接受过别人的 `v30`                                             | 保留方加入完成时重建：选 `v20` 并上传，`v30` 进历史 `REKEY`（模型 `RKC`）                                                                |
| 跨空间加入     | 关闭同步后加入另一空间，本机 `vault_sync` 里有 `v30`                                                     | 全部脱离：删除 `vault_sync` 行，条目留作 `DETACHED`；新空间的较低版本照常接收                                                            |
| 撤销换空间     | 新空间基准 `v10`，保留方旧状态 `v30`，没有自有写入                                                       | 读基准不与 `vault_sync` 比较：base 是 `v10`，重建回退到 `v10`，`v30` 进历史（模型 `RKC2`）                                               |
| 撤销换空间     | 保留方已获批准、完成之前崩溃；随后发起方更换了恢复码                                                     | 完成事务按 `ADVANCED` 装新纪元的钥匙，但不做采用的全量补发；发件只来自重建结果里的自有写入，`v30` 不会被发布（模型 `RKC`）               |
| 批准           | 批准方写了 `v/w/<e>/<J>`（`jid` 为旧申请）后永久离线；J 重置并重新申请，另一台批准                       | 另一台读到外层 `jid` 不是本次 → 条件删除遗留封装、写本次的、合并；J 只看本次 `jid` 的封装 → 完成（模型 `SASR`）                          |
| 批准           | 写了封装、合并之前崩溃                                                                                   | 启动时有 `vault_approvals` 行且仍有效 → 从写封装（409 且是本机本次的 → 继续）续做合并                                                    |
| 批准           | A 在旧空间纪元 0 登记批准 J（可能已写封装）后发起撤销，新空间纪元也从 0 开始；A 随后重启                 | 冻结事务删除登记；即使残留，登记的 `space_id` 与当前不同也只删除；J 要在新空间重新申请、经用户核对（模型 `APVX`）                        |
| 批准           | 有登记行时用恢复码打开备份，之后生成新身份                                                               | 打开备份的事务清空 `vault_approvals`；新身份不续办（单步用例 `R8-P1-01-backup`）                                                         |
| 批准           | 有登记行，另一台电脑换了纪元，本机采用新纪元                                                             | 采用事务删除旧纪元的登记；申请方经重置重新申请（模型 `APVE`）                                                                            |
| 用恢复码加入   | 合并清单成功、进 `ACTIVE` 之前崩溃；随后别的成员更换了恢复码                                             | 判定经 `join_json.trust`（第 1 步用户确认过的成员公钥）认证新纪元清单 → `ACTIVE` 并采用；核对证据随之失效，显示未核对                    |
| SAS 加入       | 第 4 步之后崩溃，随后换过纪元                                                                            | 续做用持久化的批准方公钥认证受信封装 → `ACTIVE` 并采用                                                                                   |
| 核对证据       | 换空间时保留原恢复码（`rv` 不变）                                                                        | 空间与 `vk_fp` 变了，`recovery_checked_json` 失效，显示未核对                                                                            |
| 修复恢复封装   | `verify` 之后、`repair` 之前别人重写了封装                                                               | `repair` 前置条件不符 → `VAULT_RECOVERY_STATE_CHANGED`，重新核对                                                                         |
| 用户重置       | 有 `vault_epoch_change` 行（`CHANGE`，`CLAIMED`），清单长期读不到                                        | `recovery_op` 重置：删本机记录；云端若已切换，之后经本机的自封装采用                                                                     |
| 旧纪元替换     | 采用新纪元后，旧纪元指针按 `observe` 是 `Unknown(NO_KEY)`                                                | 仍按 §6.0.4 第 4 条替换（授权来自本机已采用的纪元与待传版本），CAS 用读到的修订号                                                        |

### 9.11 交付

| 文件                                                                   | 内容                           | 谁用                                                                                                                                         |
| ---------------------------------------------------------------------- | ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/desktop/native/vault/tests/vectors/vectors.json`（WI-00 已交付） | §9.1～§9.9 的输入与期望值      | WI-01（§9.2 本机部分、§9.4）、WI-03（§9.8、§9.9 遮罩）、WI-04（§9.9 防线）、WI-08（§9.2 同步部分、§9.3、§9.6）、WI-09（§9.5）、WI-11（§9.7） |
| `apps/desktop/native/vault/tests/vectors/verify.mjs`（WI-00 已交付）   | 独立验证入口                   | CI 可以直接跑；各 WI 改向量时必须先让它通过                                                                                                  |
| `apps/desktop/native/vault/tests/vectors/model.mjs`（WI-00 r7 交付）   | 第 II 部分的可执行模型（§5.6） | WI-08～12 改同步或恢复的判定时先改模型并让它通过（新规则全绿、旧规则验红），再改代码；WI-09～11 的状态机测试按它的场景与不变量编写           |
| §9.10 的用例                                                           | 状态机与流程的期望             | 各自的 WI 写成 Rust 测试，验收时逐条对照                                                                                                     |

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
| §5.8 恢复码                                  | 「`atmv1:` + base32 + 校验位」                                             | §4.8：Crockford base32、2 字节校验、5 个一组；生成时输入最后一组确认已抄下                                                                                                                                                                                                                                                            |
| §5.5 接收                                    | 只写了 `vrev` 较大才接受                                                   | §6.2：旧纪元指针丢弃、较新纪元先采用新纪元；相同 `vrev` 不改状态，状态或正文不同按完整性错误；首次收到的墓碑与脱离标记只记高水位（§5.1）                                                                                                                                                                                              |
| §5.4 CAS 409                                 | 「认证通过后重新比较版本号，自己的较大才重写」                             | §6.3：认证不通过的情形分成不兼容、缺钥（较新纪元 / 旧纪元）、损坏；只有旧纪元允许按读到的修订号替换（同 `vrev` 跨纪元），损坏只由用户触发修复，其余都不写                                                                                                                                                                             |
| §5.8 更换恢复码                              | 「同一空间内换新纪元 `VK_{e+1}`」                                          | §6.6：`CHANGE` 的占位 → 发布封装 → 切换清单 → 采用并补发；纪元号取 `ehi + 1`、永不复用；结果不确定时按云端清单「判定」，已提交的一定转采用；首次生成是独立的 `CREATE` 步骤；每台电脑的 LK 轮换由持久标记 `lk_rotate_rv` 保证做完                                                                                                      |
| §5.8 恢复封装                                | 「VK_e 封装给当前恢复公钥」，没说谁写、写重了或写错了怎么办                | §6.6：发起方写，缺了满 1 小时任一成员补写；CAS 冲突时只按字节相同或 `mac` 判定（成员没有恢复私钥）；「已有封装」与「已核对」分开，用户输入恢复码「核对」时才验证并可修复                                                                                                                                                              |
| 保证 6「未认证的同步文档不改变本机任何状态」 | 原则                                                                       | §6.0：全部「读云端 → 判定」走同一个 `observe`；输入是本机已提交的上下文（可用钥匙、受信成员与撤销集合、清单高水位、本流程登记）；按文档种类定义认证方式（恢复封装的来源认证与内容核对分开）；结果带新鲜度，`STALE` 不改任何东西；本机已提交事实授权的既定动作（旧纪元替换、恢复封装来源认证、墓碑清理、续做）单列；用户重置按状态定义 |
| §5.7 换空间的新钥匙                          | 没说崩溃后怎么办                                                           | §3.2、§6.4、§6.5：新空间 `VK'_0` 在发布任何文档前登记进 `vault_meta.vk_fp`（`JOINING`，建锚），重试沿用，完成时转为在用                                                                                                                                                                                                               |
| §5.7 撤销边界与被撤销的电脑                  | 没说怎样把被撤销的机器对应到密钥库成员                                     | 按用户决定 D-2 = C（ATM-D-790，ADR-020 §5.7 已改）：不做这种对应。保留电脑经核对码或恢复码重新加入新空间，完成时重建（§6.5）；成员不带机器号 `site`（r5 加的已撤回）                                                                                                                                                                  |
| §5.4 `v/w` 的写入方与内容                    | 「VK_e 给该电脑的封装、发送方公钥」；封装键不含申请 ID                     | §4.5、§6.4：外层加未认证的 `jid`，只用来挑出本次申请的封装；批准先登记（`vault_approvals`）再发布；外层 `jid` 不是本次的遗留封装可以条件删除后重写                                                                                                                                                                                    |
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

## 12. 实现后的勘误：上云的最小实现（ATM-D-797）

用户原话：「别想复杂了，就是简单的本地存储 + 加密存云端 + 加密另一端获取并解密」「直接复用就好了，无非就是等同步」。同步本身也已收窄成「用户自己的两台电脑接力，同一时间通常只用一台」（ATM-D-796）。所以第 II 部分只取下面这些；表里没列的第 II 部分条文（成员与核对码、恢复码与纪元、撤销边界、指针与正文两份文档、阶段 B 的其余各表、`vault1` 等级……）推迟，只留接口。

| 项                      | 第 II 部分原文                                              | 现在的实现                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ----------------------- | ----------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 范围（§5.1、§5.5）      | 每个条目单独选「同步」；新电脑经成员批准（核对码）才拿到 VK | 本机在机器空间里（`sync_space.state = 'ACTIVE'`）时**整个密钥库**都在同步：开启、加入同步时自动进入，退出后停止。没有单独的开关，没有成员批准。加入的电脑原有的条目同样上传（ID 是各自的 ULID，不会相撞）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| VK（§4.1、§4.6）        | 随机生成，按成员用 X25519 封装，按纪元换                    | `VK = HKDF-SHA256(空间密钥, salt "atm-desk/v1", info "atm/vault-sync/v1")`（`DeskKeys::vault_key`）。同一个空间里的电脑都算得出同一把；不落盘、不进 keyring，每一轮由连接器传给密钥库服务                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| 云端对象（§4.5）        | 指针 `v/i/<V>` + 正文两份文档，清单 `v/m`                   | 每个条目版本一个不可变对象 `<D>/v/<V>/<vrev>`（CAS 0，可分片）。`V = HMAC(names, "vault:" + 条目 ID)` 的前 20 位。外层是机器空间的信封 v2（空间密钥加密），明文 `{"v":1,"id","vrev","from","del","name","kind","n","c"}`；`n`/`c` 是第二层密文：`K_sync = HKDF-SHA256(VK, salt "atm-vault-sync/v1", info "item")`，AES-256-GCM，AAD = `lp("vault-sync-item/1", spaceId, 条目 ID, vrev, kind)`，明文同 §4.4。删除是 `del: true`、没有 `name`/`kind`/`n`/`c` 的对象。两层都是**确定的封装**：内层 nonce = `HKDF-SHA256(K_sync, salt "atm-vault-sync-nonce/1", info = sha256(JCS 明文) ‖ AAD)` 的前 12 字节（值、备注与位置都绑进去），外层 IV 的派生见表格后的「外层 IV 的标签」（评审 R2-7、R3-6）。同一个 nonce / IV 不会加密两份不同的输入（评审 R1-3）。所以上传中途断了（限流、断网）再传时分片键不变：已写的分片跳过，不会留下孤儿分片                                                                                                                                                                                                                                                                                                                                                    |
| vrev（§2.3）            | 纪元 + HLC + site 的复合版本                                | 16 位小写 hex 的 HLC（只经同步规格 §2.3.1 的 `tx_hlc` / `absorb_hlc`）+ `-` + 4 位十进制 site。定长，按字符串比较                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| 本机记账（§3.1 阶段 B） | 11 张表                                                     | 一张 `vault_sync`（迁移 `0005_vault_sync.sql`）：条目 ID、vrev、是否删除、是否待传、来自哪台电脑。**不存值，也不存任何密文**：上传时才由密钥库服务用 LK 解开、用 VK 重新加密，只把 VK 密文交给连接器。`sync_outbox`、`sync_heads`、收件表、事件里都没有密钥库的东西                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| 一轮（§6.2、§6.3）      | 读指针 → 判定 → 读正文；上传按 CAS 比较版本                 | 在项目的上传、拉取、应用之后：补齐（开启、加入之前就有的条目分配 vrev、标待传）→ 拉取（列 `<D>/v/`，每个 V 取最大的 vrev，比本机新的读下来交给服务层：VK 解开 → 校验 → LK 加密落库）→ 上传（出站暂停时不传）→ 回收（本机已有最新版的条目，删掉云端的旧版本；最新的墓碑保留）。先拉后传，冲突在接收时就认得出。上传一轮最多发 16 个写请求（`UPLOAD_PUTS_PER_ROUND`：一个 2 MiB 的文件条目二十几片，一口气写完会连带项目的同步撞上中继限流），密钥库这一步只拿到自带重试的中继句柄 `relay::Patient`：读（列 `<D>/v/` 的每一页、第 0 片与每一片）、写（分片与第 0 片的 PUT）、删（回收）遇到限流时都就地等 `retry_after`（单次最多 2 秒、每个请求最多重试 4 次、一轮累计最多 10 秒）再发同一个请求（同样的 CAS 修订号与内容；写与删重发前再看一次出站暂停），不从头重来（评审 R1-2、R2-1、R3-1）；还是做不完，这一轮停在半路、不算失败，下一轮接着做；一个对象在一轮里收不完时，已经读到、核对过（键、摘要、分片号）的分片留在连接器的内存里（只留一个进行中的对象，绑定空间、逻辑键、第 0 片里的密文摘要与分片号；摘要变了、换了对象、收齐或读失败就清空；随退出同步与换空间销毁；不落盘），下一轮接着读，收齐后照常做完整摘要与 AEAD 校验（评审 R2-1）；回收也删比本机版本旧、只写了一半的版本 |
| 合并（§6.2）            | `vrev` 较大才接受；墓碑、脱离等多种状态                     | 取较新（vrev 大的）。本机还没传上去的那一版被盖掉时进 `vault_item_history`，原因 `RECONCILE`（冲突记录，LK 密文）；其余被盖掉、被删除的照常 `OVERWRITTEN` / `DELETED`。同名占用（另一个 ID 用着这个名字）、条目数已满（`ITEMS_LOCAL_MAX`）、读不懂的版本先不落库，本机密钥库再有改动（`version_seq` 变了）时重试；本机删除与远端墓碑放出名字与容量，也推进 `version_seq`（评审 R1-1）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| 接触点（§0.1）          | E1～E11 全部由第 II 部分实现                                | 只接上 E1（本机写入时分配 vrev、标待传、条目标 `SYNCED`；不在空间里时这一条回到 `LOCAL`）与 E11（状态项 `VAULT_SYNC_ON`）。E7 的断言改为：`mode` 只有 `LOCAL` / `SYNCED`，历史原因多一个 `RECONCILE`；另加 S1：`SYNCED` ⇔ 有未删除、vrev 相同的同步行。E2～E6、E9、E10 仍是阶段 A 的空实现                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| 界面（§7.3、§8.3）      | 设置页的同步区块、成员、核对码、恢复码                      | 「密钥库」页（原先在设置页，ATM-D-810 起独立成页）：新建、列表、删除，条目标「已同步 / 仅本机」与来自哪台电脑；「多台电脑」的同步列表里多一行密钥库与已同步条目数。条目列表多两个字段 `syncedFrom` 与 `pending`（这一版还没传上去：界面标「待上传」，不标「已同步」；「等待中的修改」也算上密钥库的待传数）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |

### 外层 IV 的标签

外层 IV（`crypto::seal_bytes_deterministic`）是 `HMAC-SHA256(names, 标签)` 的前 12 字节。`names` 是机器空间的名称钥：`HKDF-SHA256(空间密钥, salt "atm-desk/v1", info "names")`。标签不是 `lp` 编码，而是下面这一行 UTF-8 文本，没有空格，尖括号部分按实际值替换：

```text
iv/1|<逻辑键的字节长度>:<逻辑键>|1:<压缩标志>|64:<摘要>
```

- 逻辑键的字节长度用十进制。
- 压缩标志是 `0` 或 `1`。
- 摘要是 `sha256(真正送进 AEAD 的字节)` 的小写 hex，共 64 个字符。送进 AEAD 的是压缩之后的字节（明文超过 1024 字节才 deflate），换了压缩实现、压出不同的字节，IV 也随之不同。

协议向量见 `sync-protocol/tests/desk_envelope_keys.rs::the_deterministic_iv_matches_the_documented_encoding_and_the_vector`。

推迟、只留接口：恢复码（§4.8、§6.6）；成员批准与核对码（§6.4）；撤销电脑后的轮换（VK 跟着空间密钥走，同步规格 §6.15 换空间时一起换；被撤销的电脑已经拿到的值收不回，与 ADR-020 T6 相同）；授权（grants）与运行器的同步（随运行器冻结）；`SYNC_ITEMS_MAX`、`SYNC_BYTES_MAX`；冲突逐条处理的界面；E2～E6、E9、E10 的同步分支。

显示与复制（§6.12 的前三条）已经接上（ATM-T-1302，2026-12-18）：密钥库页每个文本条目有「显示」「复制」，路由是总表 #135、#136。保存为文件、`.env` 导入导出仍未做。

## 13. Agent 取用密钥：按项目授权一次（ATM-D-805，ATM-T-1304）

用户原话（2026-12-19）：「按项目授权一次，接着做 Agent 取用密钥直接可用」。它取代 ADR-020 的 S2（按命令授权）与 §6、§8 里由 ATM 代跑命令的那一套；那些代码继续冻结，没有入口。

| 项         | 做法                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 授权       | 项目页标题行的「密钥库」开关，或「密钥库」页 →「项目授权」，直到关掉。范围（ATM-D-810）是密钥库的**全部文本条目**（以后新加的也在内），或者**仅选中的**分组（之后进组的也在内）与条目。第一次打开先选范围；关掉立即生效，范围留着，再打开还是它                                                                                                                                                                                                                            |
| 存储       | 迁移 `0006_vault_project_access.sql`、`0007_vault_groups_scope.sql`：`vault_project_access(project_id, granted_at, enabled, scope)` 与 `vault_project_items(project_id, item_id)`；`enabled = 1` 才是授权了。0006 已有的授权迁移后是「全部」。只在本机：不同步、不进项目包、不随项目恢复；从整库备份恢复时清空（备份之后撤销的授权不能复活），由用户重新授权（本机钥匙文件不在备份里，恢复时从现在的数据目录带过去）；永久删除项目、删除条目时跟着删。项目在垃圾箱里时不给 |
| 用户路由   | #137 `GET /api/v1/vault/access`（`vault.read`，关掉的也列，带 `enabled`、`scope`、`itemIds`、`groups`）、#138 `PUT /api/v1/vault/access/:code` `{allow, scope?, itemIds?, groups?}`（`vault.grant`；`scope` 是 `ALL`，或 `SELECTED` 加 `itemIds`、`groups`，合起来至少一个，不给时沿用上次的）、#142 `PUT /api/v1/vault/groups` `{itemIds, group}` 或整组 `{from, group}`（`vault.write`）                                                                                 |
| Agent 路由 | #139 `GET /api/v1/secrets` → `{project, names, groups}`；#140 `POST /api/v1/secrets/use` `{names, project?, cwd?, agent_id?}` → `{project, values}`；#143 `PUT /api/v1/secrets/group` `{names, group, …}` → `{group, moved}`。能力 `vault.use`。项目用 `project` 写明，或由 `cwd` 认（规则同 `atm_begin`）                                                                                                                                                                 |
| 命令行     | `atm secret list`；`atm secret run -e <名字> [-e <变量>=<名字>]… -- <命令> [参数…]`；`atm secret group <分组> <名字>…`                                                                                                                                                                                                                                                                                                                                                     |
| MCP        | 没有工具给值。项目已授权时，`atm_begin` 回执多一个 `secrets: {names, run, set, more?}`（至多 20 个、合计 400 个字符的名字，与可以照抄的命令）；否则回执逐字节不变                                                                                                                                                                                                                                                                                                          |
| 使用记录   | 先记录后使用：一个写事务核对授权、写 `vault_audit`（`ITEM_USE`，条目 ID、Agent、项目 ID 记在 `grant_id` 列）、更新 `last_used_at`、读出密文；提交之后才解密，没做成就把那一条改成 `REFUSED:<错误码>`。授权与撤销记 `PROJECT_ALLOW`、`PROJECT_REVOKE`                                                                                                                                                                                                                       |

`atm secret run` 的执行（`atm_vault::inject`）：

- 命令在 Agent 自己的终端里跑：继承工作目录、环境与标准输入，只多出写明的几个变量；退出码就是命令的退出码，没能启动是 127。程序按 PATH 与 PATHEXT 找。
- 标准输出与标准错误里出现的值换成 `[REDACTED]`（原文与 base64、hex、百分号、JSON 转义、本机代码页这些常见写法），其余字节原样转出。长值被程序按终端宽度折成几行（Windows PowerShell 5.1 的报错、`base64`）时，两边都去掉空白再找整条的值，中间真的有换行就把每一行里的那一段换掉；对不上整条的一个字节也不改（去掉空白后 12 字节以上的值才这样找）。逐行刷新的程序里，一行只以值的头几个字节（不到 8 个）结尾时，那几个字节会先放出去。有输出写不出去（磁盘满）时说明输出不完整，命令成功也返回 1。短于 `MASK_MIN` 的值不遮。
- 命令与它的后代在一个关闭即结束的 Job 里：`atm` 结束，它们也结束。主进程退出后最多再等 `PIPE_GRACE_S` 秒，让后代放开输出；已经输出的内容照常交完。
- `PATH`、`TEMP` 这类会改变命令怎么跑的变量名不能用来放密钥。

Agent 存密钥（ATM-D-807，ATM-T-1308），用户原话（2026-12-19）：「我目的就是让 agent 能自己存，而不是让我来代存」：

- `atm secret set <名字>`，来源是 `--from-file <文件>`（可加 `--key <键>` 取 `.env` / `.properties` 的一行，规则同 §6.12；或加 `--base64` 存二进制文件）、`--from-env <变量>`，不写时是标准输入。只有一行的内容去掉行尾换行，多行的原样保存。写在命令行里的值不收，看不懂的参数不回显。读值在 `atm_vault::intake`。
- 路由 #141 `POST /api/v1/secrets` `{name, value, replace?, project?, cwd?, agent_id?}` → `{name, replaced}`，能力 `vault.store`。存成 `env` 条目，走 §6.1 的同一个写事务。错误信封不带回值（`without_value`）。没有 MCP 工具。
- **新建不用授权**，也不要求在某个项目里；认得出项目时记进使用记录（`ITEM_CREATE`，Agent 与项目 ID）。同名时报 `INVALID_ARGUMENT`，`fix` 指向 `replace`。
- **覆盖**要 `replace: true`，并在写事务里核对项目授权（同取用）；旧值进历史，记 `ITEM_UPDATE`。
- 已获准的项目，`atm_begin` 回执的 `secrets` 多一个 `set`（可以照抄的命令）；还没有条目时 `names` 是空的，也给。

限定范围与分组（ATM-D-810，ATM-T-1310），用户原话（2026-12-20）：「我可以直接在活动项目里有个开关，授权使用密钥库，然后为了完善点，可以勾选仅限部分可见的密钥或者全部，然后密钥库里面的密钥可以分一下组，方便选择」：

- 限定了范围的项目里，没选中的条目对 Agent 等于不存在：`secret list`、`atm_begin` 回执、取用、移动分组都一样，报错里的 `available` 也只有能取用的。用 `--replace` 换没开放的条目报 `USER_AUTHORIZATION_REQUIRED`。新建撞上没开放的同名条目仍报「已经有这个名字」（名字唯一，瞒不住）。
- Agent 用 `secret set` 新存的条目，在它的项目限定了范围时自动放进范围：值本来就是它给的。
- 可以选整个分组（ATM-D-811，用户原话（2026-12-20）：「之后新加进分组的密钥得会自动开放给它才行捏」），也可以选单个条目。授权了分组的项目能用组里的全部文本条目：进组就能用，移出就收回（单独选上的除外）。谁都可以往分组里放，包括别的项目的 Agent：它防的是误用。
- 分组授权按名字记在 `vault_project_groups(project_id, grp)`（迁移 `0008_vault_project_groups.sql`），去向与 `vault_project_items` 相同。分组空了授权也留着，界面照样列出来：删掉再存回同一个分组的密钥照旧能用。
- 整组改名、解散用 #142 的 `{from, group}`，授权过它的项目照旧能用里面的条目：新名字还没有条目时授权跟着改名；解散、并进已有的分组时换成逐条选中，不把那个分组原来的条目也开放出去。
- Agent 移动条目，或用 `--replace --group` 换分组时，它自己的项目照旧能用那一条（没有授权新分组就单独选上）。
- 分组是条目上的一个名字（`vault_items.grp`，至多 40 个字符，空的是未分组），不是单独的表：没有条目的分组不存在；改名、解散是把里面的条目一起移走。移动分组不动值、`version` 与历史，记一条 `ITEM_UPDATE`。
- 分组、授权与范围都只在本机，不同步。条目按整条取较新（§12），为移动分组生成新版本会让没改过的旧值盖过另一台电脑的新值，或让删掉的条目回来（评审 r1 R1-1）。

不承诺：

- 这是**防误用，不是沙箱**。命令本身读得到值；获准项目里的 Agent 能让它跑的命令把值写到文件、发到网上，或换一种编码躲过遮罩。遮罩只防值不经意地进对话。
- 授权按项目核对，但项目由调用方声明：拿着 ATM 的 Agent 凭证、在这台电脑上运行的任何程序都能声称自己在某个获准的项目里。所以任何一个项目能取用的条目，对本机的 Agent 实际上都是可取用的；限定范围缩小的是这个集合。
