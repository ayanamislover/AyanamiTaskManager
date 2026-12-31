# 多台电脑同步协议规格（机器空间 v1）

状态：WI-00（ATM-T-1247）定稿。**WI-00 规格经 8 轮评审，r8 APPROVED**；r8 的 2 个 P2、1 个 P3 已在定稿提交中处理（评审与回应：`output/peer-ATM-T-1247-r1.md` / `-r1-response.md` 至 `-r8.md` / `-r8-response.md`）。设计依据是 [ADR-019](./adr/ADR-019-cross-device-sync.md) r6（已通过评审）；后续各 WI 照本文写代码、写测试。本文把 ADR 精确到可以实现，**不改变 ADR「已拍板」里的任何决定**；与 ADR 文字不一致的地方，以本文为准，ADR 对应位置有一句指过来（见 §11）。

`native/` 指 `apps/desktop/native/`。行号对应基线 `db17cfb2`。§3.3、§3.4 的 SQLite 行为与 §10 的向量都实际跑过（SQLite 3.50.4；Node 24 的 `Number`、`crypto`），见 §10.0。

## 0. 约定

- **必须 / 不得**是实现要求，评审与守卫按它验收；**建议**可以不照做，但偏离要在代码注释里写原因。
- 「机器空间」指多台电脑共用的同步空间（ADR §7）；「手机空间」指 [mobile-sync.md](./mobile-sync.md) 里电脑与手机之间的空间。两者的前缀、密钥派生、配对码都分开，本文的任何对象都不写进手机空间。
- 「单元」指同步单元（ADR §1.1）；「镜像」指单元在某个版本上的列值；「原始头版本」指按 §6.3 合并出的、尚未经业务投影（§6.5）的头版本。
- 时间：`hlc` 见 §2.3；「中继时间」见 §2.4；文中的「天、小时」都是按本机单调时钟与 hlc 物理部分计算的时长，不依赖时区。
- JSON：线上与库里存的 JSON 都是 UTF-8。参与摘要的 JSON 一律按 §2.6 规范化，其余 JSON 只要求能被解析。

## 1. 常量总表

实现必须把下表定义成一个模块里的常量（Rust：`sync-protocol/src/desk/limits.rs`），测试引用常量而不是写死数字。所有「大小」都按**明文字节**定义，写入方不需要先加密再判断；§5.1 证明了明文上限蕴含封装后的片数上限。

| 名称                         | 值                                                  | 用在哪                                                             |
| ---------------------------- | --------------------------------------------------- | ------------------------------------------------------------------ |
| `PROTOCOL_LEVEL`             | 1                                                   | §5.3、§6.17                                                        |
| `KEY_PREFIX`                 | `atm2`                                              | §2.8                                                               |
| `HKDF_SALT`                  | `atm-desk/v1`                                       | §5.1                                                               |
| `PAIRING_PREFIX`             | `atmd1:`                                            | §5.2                                                               |
| `PAIRING_TTL`                | 24 小时                                             | §5.2                                                               |
| `MAX_SITE`                   | 9,999                                               | §2.1                                                               |
| `ROSTER_MAX_ENTRIES`         | 256                                                 | §5.3                                                               |
| `NO_SEGMENT`                 | 1,000,000                                           | §2.10                                                              |
| `NO_MAX_IN_SEGMENT`          | 999,999                                             | §2.10                                                              |
| `SUFFIX_MIN` / `SUFFIX_MAX`  | 6 / 11 个字符                                       | §2.11 消歧写法                                                     |
| `MAX_Q`                      | 2⁵³ − 1                                             | §2.2                                                               |
| `PART_CHARS`                 | 160,000                                             | §5.1                                                               |
| `OBJECT_MAX_PLAINTEXT`       | 4 MiB（4,194,304 字节），**最终序列化后的完整明文** | 批、段、分区、B 对象、大镜像块（每个对象整体）                     |
| `RECORD_MAX`                 | `OBJECT_MAX_PLAINTEXT` − 1 KiB（4,193,280 字节）    | 一条事务记录序列化后的上限（给批的外壳留余量，§5.8）               |
| `CHUNK_RAW_MAX`              | 3,145,536 字节                                      | 大镜像每块的原始字节数（base64url 后 4,194,048 字符，§5.11）       |
| `MUTABLE_MAX_PLAINTEXT`      | 112 KiB（114,688 字节）                             | 名册、设备文档、清单、领取文档、项目清单                           |
| `MUTABLE_SOFT_PLAINTEXT`     | 84 KiB（86,016 字节）                               | 清单到这里就先做流退休（§6.9）                                     |
| `LARGE_MIRROR_BYTES`         | 160 KiB                                             | 镜像或事件超过就外置（§5.11）                                      |
| `SEGMENT_TARGET_BYTES`       | 128 KiB                                             | §6.9                                                               |
| `SEGMENT_EVERY`              | 1 小时，或自己的批超过 64 个                        | §6.9                                                               |
| `PARTITION_TARGET_BYTES`     | 1 MiB                                               | §5.10 分区拆分                                                     |
| `PARTITION_MAX_PREFIX`       | 8 位 hex                                            | §5.10                                                              |
| `CHECKPOINT_LOG_BYTES`       | 4 MiB（某条流未覆盖日志的明文）                     | §6.8                                                               |
| `CHECKPOINT_EVERY`           | 7 天                                                | §6.8                                                               |
| `GC_GRACE`                   | 7 天（满额清理时 1 小时）                           | 回收日志、回收被 CAS 换掉的对象（§6.9、§6.11）                     |
| `ORPHAN_GRACE`               | 1 小时                                              | 孤儿回收的候选过滤（§6.9）；只为少打断正在进行的发布，不承担安全性 |
| `OUTBOX_KEEP`                | 被一份已生效 30 天的清单覆盖                        | §6.9                                                               |
| `CONFLICT_KEEP`              | 180 天                                              | §6.4                                                               |
| `VERSION_META_KEEP`          | 180 天                                              | §6.4                                                               |
| `BRIEF_CONFLICT_DAYS`        | 7 天，最多 3 行                                     | §6.4                                                               |
| `BASELINE_WAIT`              | 1 小时                                              | §6.2                                                               |
| `STAGE_NOTICE`               | 1 小时（列出并重拉）、7 天（设置页提示）            | §6.2                                                               |
| `CLAIM_LEASE`                | 10 分钟                                             | §6.12                                                              |
| `CLAIM_TIMEOUT`              | 3 秒                                                | §6.12                                                              |
| `CLAIM_RETRIES`              | 2                                                   | §6.12                                                              |
| `ONLINE_WINDOW`              | 60 秒                                               | §6.12                                                              |
| `UPLOAD_DEBOUNCE`            | 1.5 秒                                              | §6.10                                                              |
| `POLL_LONG` / `POLL`         | 25 秒长轮询 / 4 秒定时轮询                          | §6.10                                                              |
| `DEVICE_DOC_EVERY`           | 5 分钟；7 分钟内算在线                              | §5.4                                                               |
| `CLOCK_SAMPLES`              | 5                                                   | §2.4                                                               |
| `CLOCK_SAMPLE_MAX_SKEW`      | 1 年                                                | §2.4                                                               |
| `CLOCK_SWITCH`               | 2 分钟                                              | §2.4                                                               |
| `CLOCK_SAMPLE_TTL`           | 24 小时                                             | §2.4                                                               |
| `CLOCK_ANOMALY`              | 1 小时                                              | §6.2                                                               |
| `QUOTA_DEFAULT`              | 500 MB（524,288,000 字节）                          | §6.11                                                              |
| `CLEAN_START` / `CLEAN_STOP` | 70% / 60%                                           | §6.11                                                              |
| `MAINT_RESERVE`              | 6 MiB 与 50 个文档                                  | §6.11                                                              |
| `T_STEP`                     | 30 天                                               | §6.11                                                              |
| `QUOTA_RETRY`                | 10 分钟                                             | §6.11                                                              |
| `INSTALL_BUDGET`             | 60 秒（`submit_with` 专用预算）                     | §6.8 安装检查点                                                    |
| `REKEY_CATCHUP`              | 2 分钟                                              | §6.15                                                              |
| `REBUILD_BUDGET`             | 60 秒（`submit_with` 专用预算）                     | §6.15（R6-P2-02）                                                  |
| `REKEY_OLD_KEEP`             | 30 天                                               | §6.15                                                              |
| `B_MAX_REFS`                 | 256                                                 | §5.12（R6-P2-03）                                                  |
| `MASK_AFTER`                 | 10 分钟                                             | 配对码显示后自动遮住                                               |

## 2. 标识与编码

### 2.1 机器号 `site`

- 整数 0～`MAX_SITE`。建空间的机器是 0，之后按名册的 `nextSite` 递增分配（§5.3），**永不复用**。
- 在 rev 里编码成 8 位小写 hex（`00000001`）；在流 ID、界面与编号里写十进制（`S1`）。

### 2.2 化身 `inc` 与流

- `inc`：宿主进程每次启动生成的 64 位随机数，编码成 16 位小写 hex。取自操作系统随机源（与 `crypto.rs` 的 `random_bytes` 相同）。
- **流** = （项目或知识库, `site`, `inc`）。流 ID 字符串 `"{site:04}.{inc}"`，例：`0001.9f3c2a7b10e4d5c6`。项目与知识库各自一组流，ID 只在组内唯一。
- **流序号 `q`**：流内从 1 连续递增，上限 `MAX_Q`。只在流真的有事务要上传时才创建流（ADR §9「流只在真的有数据时登记」）。

### 2.3 HLC

- 64 位无符号整数：高 48 位是 Unix 毫秒，低 16 位是计数。按无符号整数比较。
- `hlc_last` = `sync_space.hlc`（§3.1），本机分配过或见过的最大 HLC，只增。**只有 §2.3.1 的两个函数读写这一列**；其他代码（包括密钥库的写事务，`docs/secrets-vault.md`）不得直接 `UPDATE` 它。
- `phys` 超出 48 位（`phys >= 2^48`）时拒绝这次时间来源，回退本机时钟；本机时钟本身超出 48 位时报内部错误（约公元 10889 年，不会发生）。计数部分 +1 溢出时自然进位到毫秒部分。
- 编码：16 位小写 hex，定宽。

#### 2.3.1 HLC 分配公共入口

```text
sync::tx_hlc(tx) -> Option<Hlc>:              // 本机写入要一个时间戳
  没有 sync_space 行 → None                    // 本机没加入机器空间，不需要 HLC
  本事务已经分配过 → 返回同一个值                // 缓存在本连接的 TxState（§6.1.2），commit_hook / rollback_hook 清空
  h = max(hlc_last + 1, phys() << 16)          // phys 按 §2.4
  UPDATE sync_space SET hlc = h；记进 TxState；return h

sync::absorb_hlc(tx, h):                      // 本机看到了一个 HLC 为 h 的版本
  if 本事务已经调用过 tx_hlc: INTERNAL_ERROR（SYNC_HLC_ORDER）
  UPDATE sync_space SET hlc = max(hlc, h)      // 没有上限
```

- **分配**：一个 SQLite 写事务至多分配一次，事务里所有需要 HLC 的写者共用同一个值：flush（§6.1.2，第一次 flush 时调用）、`touch`（§6.1.2）、密钥库的写事务等。flush 不另行分配；同一事务里别的写者先调用了 `tx_hlc`，flush 拿到的是同一个值，反之亦然。
- **吸收**：凡是把别的机器的版本写进本机原始状态的路径，都在同一个事务里调用 `absorb_hlc`，参数是写进去的全部版本里最大的 HLC：应用事务（§6.2，`tx.hlc`）、安装检查点（§6.8）、换钥保留机器重建（§6.15.2，R3-P1-03）。这三条路径都在 `sync_applying` 下进行，不产生本机版本，不调用 `tx_hlc`，所以 `SYNC_HLC_ORDER` 只用来抓实现错误。
- 换空间（§6.15）时 `sync_space` 原地更新，`hlc` 列保留原值，不随空间重置。
- 事务回滚时分配或吸收的值一起回滚；回滚的事务没有发布过任何东西，之后重用同一个值无害。
- 由此 §8 的 P3（因果）成立：本机任何版本都是在吸收之后分配的，所以大于本机见过的任何版本。

### 2.4 物理时间来源

连接器维护一个时间来源状态：

```text
samples: 最近 CLOCK_SAMPLES 个合法样本 (relay_ms, local_wall_ms, local_mono_ns)
合法样本：响应 Date 头能按 RFC 9110 IMF-fixdate 解析，|relay_ms − local_wall_ms| ≤ 1 年
skew = median(relay_ms − local_wall_ms)               // 偶数个取较小的中位数
anchor = 最近一个样本
phys() =
  if samples 为空 或 anchor 超过 CLOCK_SAMPLE_TTL 或 进程重启后尚无新样本:
      local_wall_ms                                     // 来源 LOCAL
  elif |skew| ≤ 2 分钟:
      local_wall_ms                                     // 来源 LOCAL
  else:
      anchor.relay_ms + (now_mono_ns − anchor.local_mono_ns) / 1e6   // 来源 RELAY
```

- 所有运算用带溢出检查的 `i128`；任何一步溢出或结果为负，本次按 `LOCAL` 处理。
- 每个本机事务把时间来源（`LOCAL` / `RELAY`）记在 `sync_outbox.time_source`，设置页可查。
- 「当前中继时间」（领取有效性用，§6.12）= `local_wall_ms + skew`；没有合法样本时等于 `local_wall_ms`。

### 2.5 rev

- **rev = (hlc, site, digest)**，按三元组数值比较。
- 编码：`<hlc 16 hex>.<site 8 hex>.<digest 64 hex>`，共 90 个字符。定宽保证**字符串字典序与数值序相同**；实现可以直接比较字符串，测试要有「S10 与 S2」「hlc 进位」的向量。
- `base`：写入时本机该单元的原始头版本 rev；新建为 `null`。
- `cr`（创建版本）：可编号单元第一次写入时的 rev，之后每个版本原样携带，不变（§6.7）。

### 2.6 规范化 JSON 与摘要

- **规范化**：按 RFC 8785（JCS）。对象键按 UTF-16 码元排序；字符串按 JCS 转义；数字按 ECMAScript `Number.prototype.toString`（JCS §3.2.2.3）。不得出现 NaN、±∞。
- Rust 实现不得直接用 `serde_json` 的 f64 输出（`1.0` 会写成 `1.0`，JCS 要求 `1`）。WI-06 提供 `jcs::to_vec`，并带向量：`1.0→1`、`0.1→0.1`、`-0.0→0`、`1e21→1e+21`、`1e-7→1e-7`、`123456789012345680000→123456789012345680000`、字符串里的 `U+2028`、代理对。
- **单元摘要** `digest = SHA-256(JCS({"t": 单元类型, "id": 单元身份, "d": 0 或 1, "v": 镜像或 null}))`，`d = 1` 表示删除（此时 `v` 为 null）。**不含** `base`、`cr`、`hlc`、`site`。
- **检查项内容摘要**（评审绑定，ADR §2.5）：`ck_digest(K) = hex(SHA-256(JCS({"evidence_required": K.evidence_required, "kind": K.kind, "title": K.title, "weight": K.weight})))`，64 位小写 hex。`review_requests.parent_checklist_digest` 存的就是它。
- 镜像里列值的类型：TEXT → 字符串；INTEGER → JSON 整数；REAL → JSON 数字；NULL → `null`。`*_json` 列**按存储的原文作为字符串**放进镜像，不解析、不重排，所以同一行的摘要稳定。布尔列（SQLite 里的 0/1）保持整数。

### 2.7 单元身份

- 单元类型是 §4 表里的短代码（如 `wis`）。
- 单元身份是一个 JSON 值：单列主键是字符串（行 `id`）；自然键是数组（关系边 `[source_id, target_id, relation_type]`、对照 `[old_key, entity_id]`）；知识条目是 slug 字符串。单元身份**不含** `project_id`；它属于哪个项目由所在的流、批、分区决定（每个事务记录只属于一个项目，§5.8）。
- 单元键（本机索引与日志用）`unit_key = t + "|" + JCS(id)`，例：`wis|"01J…"`、`rel|["01A…","01B…","BLOCKS"]`。

### 2.8 文档键

`<D>` = `atm2/<spaceId>`，`spaceId` 是 12 个随机字节的小写 hex（24 位，与手机空间同一格式，`sync-protocol/src/keys.rs:31-34`）。全部键满足中继的 `^[A-Za-z0-9_./-]{1,200}$`（`apps/relay/src/documents.ts:12`）。

| 键                               | 说明                                                                       | 最长 |
| -------------------------------- | -------------------------------------------------------------------------- | ---- |
| `<D>/roster`                     |                                                                            | 36   |
| `<D>/dev/<deviceId>`             | `pc-` + 12 hex                                                             | 49   |
| `<D>/code/<C>`                   | `C` 20 hex                                                                 | 55   |
| `<D>/revoked`、`<D>/moved/<n>`   | `n` 十进制 site                                                            | 40   |
| `<D>/p/<P>/m`                    | `P` 20 hex                                                                 | 54   |
| `<D>/p/<P>/cm`                   |                                                                            | 55   |
| `<D>/p/<P>/k/<E>`                | `E` 20 hex                                                                 | 75   |
| `<D>/p/<P>/b/<stream>/<q0>`      | `q0` 16 位十进制补零                                                       | 93   |
| `<D>/p/<P>/g/<stream>/<q0>-<q1>` |                                                                            | 110  |
| `<D>/p/<P>/c/<A>`                | `A` 32 hex，**每次写入随机生成**（§2.9）                                   | 87   |
| `<D>/p/<P>/o/<stream>/<q0>-<k>`  | 事务记录里大镜像的块；`k` 是该记录内的块序号，地址由 `(stream, q, k)` 决定 | 98   |
| `<D>/p/<P>/x/<A>`                | 发布者为分区新写的大镜像块，`A` 32 hex 随机                                | 87   |
| `<D>/kb/…`                       | 知识库：同项目的各键，`p/<P>` 换成 `kb`，没有 `m`、`k`                     | 更短 |
| `<D>/h/<s>-<t>/<E>/<rev>/<i>`    | 随任务带过去的代码（ADR-021 第 4 节）：从 `s` 到 `t` 号机的一份的第 `i` 段 | 90   |
| 分片 `<逻辑键>.<d>.<i>`          | `d` 16 hex，`i` 1～47                                                      | 130  |

### 2.9 哈希名与对象地址

用机器空间的 `names` 钥（§5.1）做 HMAC-SHA256，取 hex 前若干位：

| 名  | 输入                                   | 位数 |
| --- | -------------------------------------- | ---- |
| kid | `"kid"`                                | 8    |
| `P` | `"project:" + project_id`              | 20   |
| `C` | `"code:" + 项目代码`                   | 20   |
| `E` | `"item:" + project_id + ":" + 任务 id` | 20   |

`P` 用项目 ID 而不是代码：同代码不同 ID 的项目合并前后要能区分（ADR §5.2）。

**对象地址 `A`**（分区、B 对象、大镜像块）：每次写一个新对象时取 16 个系统随机字节的小写 hex，**不由内容决定**。对象内容的完整性由引用方记下的 `h`（明文 SHA-256）校验。这样新写入永远不会与已有对象（包括等待回收的孤儿）同址，回收的安全性只需要考虑「按引用复用」一条路径（§6.9，R1-P1-09）。

### 2.10 编号

- 原机器（项目的 `home_site`）条目 `local_no = n`；机器 `s` 的条目 `local_no = (s + 1) × NO_SEGMENT + n`，`1 ≤ n ≤ NO_MAX_IN_SEGMENT`。
- 拆分：`local_no < NO_SEGMENT` → `(home, n)`；否则 `s = local_no / NO_SEGMENT − 1`、`n = local_no % NO_SEGMENT`。`s > MAX_SITE` 或 `n = 0` 是数据错误。
- 计数器名：原机器沿用现有的七个（`work_item`、`record`、`blocker`、`objective`、`milestone`、`review_request`、`review_submission`，见 `store/src/events.rs:180` 的调用方）；机器 `s` 用 `<名>@s<s>`，`next_value` 存 `n`，取号时加上段基数。
- 对外的写法一律由 `ProjectKeys`（§6.7）决定；`domain/src/keys.rs:19-43` 的格式化函数只在 `ProjectKeys` 内部使用。

### 2.11 消歧写法（R1-P1-01、R2-P1-01、R2-P1-02）

规则只有一条：**ATM 输出的编号永远能直接写；对照表里的旧编号永远不会写到错的对象上。**

- **规范键**：任何输入编号先解析成 `(项目, 类, 段机器号 s, n)`，再生成规范写法 `canon`：项目代码大写；原机器条目不带机器段，其余带 `S<s>`（`s` 十进制、无前导零）；`n` 按 `keys.rs` 的位数补零（任务、阻塞、评审 4 位，记录 3 位，超过位数时原样）。例：`atm-s01-t-12`、`ATM-S1-T-000012` 的 `canon` 都是 `ATM-S1-T-0012`。**歧义判断、候选查找一律用 `canon`**，不用原字符串；`ali.old_key` 也只存 `canon`。
- **歧义集合** `AK` = 项目对照表（`ali` 事实）里的全部 `old_key`，不分来源：D4 合并（`src = MERGE`）与克隆、恢复造成的相撞改号（`src = RENUMBER`）一视同仁（N10、R3-P1-06 的语义）。
- 用 `canon ∈ AK` 的编号**写入**：返回 `KEY_AMBIGUOUS`，不执行（§6.7.3）。读取：返回当前持有这个号的条目，附 `notice`。
- 当前持有某个号的条目，它的 `canon` 如果落在 `AK` 里，就需要另一种写法：
  - 原机器条目（`canon` 不带机器段）：输出带实际原机器号的写法 `ATM-S<home>-T-0012`（N10 = B）。解析时 `S<home>` 写法直接定位原机器那条，不做歧义判断（`ali.old_key` 是 `canon`，`canon` 从不带 `S<home>`）。
  - 本来就带机器段（只会出现在相撞改号里）：输出 **`canon + "~" + 后缀`**，后缀是条目 ID（26 位 Crockford base32 ULID）末尾的 `L` 个字符，`L` 从 `SUFFIX_MIN` 起，取能把这个号的全部候选（当前持有者，加上 `ali` 里 `old_key = canon` 的全部实体）互相区分开的最小值。例：`ATM-S1-T-0012~7RX4QD`。
  - **后缀出口**：`SUFFIX_MAX` 位仍区分不开（两个 ULID 末尾 11 位相同），输出**完整 ID 写法** `CODE~<26 位 ULID>`，例 `ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2`。完整 ID 必然唯一；最长 12 + 1 + 26 = 39 个字符。带后缀的写法最长 28 + 1 + 11 = 40。两者都不超过 `task_key` 的上限 40（`http/src/tools.rs:39`；项目代码最长 12，`store/src/package.rs:1189-1198`）。
- **解析**：
  - `X~S`（`S` 6～11 个 Crockford 字符，转大写）：在 `canon(X)` 的全部候选里找 ID 以 `S` 结尾的：恰好一个 → 就是它；没有 → 该类的 `*_NOT_FOUND`；多个 → `KEY_AMBIGUOUS`，候选给完整 ID 写法。
  - `CODE~<ULID>`：按 ID 在本项目里找，类由参数决定（`task_key` 只找任务，依此类推）；找不到 → `*_NOT_FOUND`。在同步过的项目里，这种写法任何时候都可以用，不限于相撞的条目（适用范围见下一条）。
  - 后缀与完整 ID 都必须与条目 ID 一致，不会被误用到别的条目。
- **适用范围**（WI-01 代码评审认可的收窄）：扩展写法——`~` 后缀、`CODE~<ULID>`、`S<n>` 机器段——只在**同步过的项目**（`home_site` 非空）里接受。从未同步的项目只认原来的写法，行为与报错（错误码、文案、`details`）逐字节不变：扩展写法在那里照原来的规则处理（认不出的按原来的不是编号或格式错误）。本机没有的项目代码同样只按原来的写法认。
- 所有接受编号的入口（服务、CLI、手机 `is_task_key`、`sync-protocol` 的键校验，`sync-protocol/src/keys.rs:71-74`、`packages/sync-protocol/src/keys.ts:12` 目前都拒绝 `~`）都要认这两种写法，并在服务层完成候选实体解析（WI-01、WI-13）。不在歧义里的编号从不输出这两种写法。

## 3. 数据模型

全部新表与新列在一个迁移 `NNNN_multi_device_sync.sql` 里，`NNNN` 在合入时取下一个可用编号（不写死：密钥库等其他工作可能先占用 `0002`；本文与各 WI 的验收都按文件名后缀引用它）。现在只有 `0001`，迁移表见 `store/src/lib.rs:120-135`。迁移**不得**修改任何复制列的值。已有的 `sync_state`、`sync_processed`、`sync_published`（`0001_schema_v1.sql:538-550`）属于手机同步，不改、不复用。

### 3.1 新表

```sql
-- 本机在机器空间里的身份。没有加入任何空间时没有这一行。秘密（空间密钥、中继 token）不进库（DPAPI 文件，ADR-017）。
CREATE TABLE sync_space (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  space_id TEXT NOT NULL, device_id TEXT NOT NULL, site INTEGER NOT NULL,
  inc TEXT NOT NULL,                -- 本次运行的化身，启动与换钥切换时改写
  level INTEGER NOT NULL,
  hlc TEXT NOT NULL,                -- §2.3，16 hex
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','REVOKED','REKEYING')),
  joined_at TEXT NOT NULL
);

-- 每个项目（project_id = '' 表示知识库）在空间里的状态。
CREATE TABLE sync_projects (
  project_id TEXT PRIMARY KEY,
  p_hash TEXT NOT NULL,             -- §2.9 P；知识库为 'kb'
  state TEXT NOT NULL CHECK (state IN ('ACTIVE','PAUSED','LEFT','RECONCILING','DETACHED','REKEY_CUT')),
  cm_revision INTEGER NOT NULL DEFAULT 0, cm_gen INTEGER NOT NULL DEFAULT 0,
  installed_space TEXT,             -- 基础证明（§6.8）：本机原始状态包含空间 installed_space 第 basis_gen 代清单的全部效果
  basis_gen INTEGER,                --   两列同时为 NULL = 还没有基础；只在安装、安装判断、自己发布、换钥切换的事务里写
  policy_gen INTEGER NOT NULL DEFAULT 0, history_floor_ms INTEGER NOT NULL DEFAULT 0,
  last_seen_relay_at TEXT
);

-- 触发器只看这张小表：行存在 = 该项目该范围正在捕获。
CREATE TABLE sync_scope (
  project_id TEXT NOT NULL, scope TEXT NOT NULL CHECK (scope IN ('base','records','kb','sessions')),
  PRIMARY KEY (project_id, scope)
) WITHOUT ROWID;

-- 应用远端数据、写投影时持有。必须在 main 库：触发器不能引用 temp 库的表。持有规则见 §6.1.5。
CREATE TABLE sync_applying (singleton INTEGER PRIMARY KEY CHECK (singleton = 1));

-- 触发器标脏。普通 rowid 表（update_hook 只对 rowid 表触发），不设唯一约束（触发器里不用 UPSERT），flush 自己去重。
CREATE TABLE sync_dirty (project_id TEXT NOT NULL, unit_type TEXT NOT NULL, unit_id TEXT NOT NULL);

-- 本机发布过或收到过的单元（引用闭包用）。
CREATE TABLE sync_known (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 发件表：一个 SQLite 写事务在每个项目（及知识库）各有一条或几条记录（§6.1.2），共用 ltx 与 hlc。
CREATE TABLE sync_outbox (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  ltx TEXT NOT NULL,                -- 本机事务 ID（16 随机字节 hex），同一 SQLite 事务的全部记录相同
  project_id TEXT NOT NULL, part INTEGER NOT NULL,   -- 一个项目的超大事务在 flush 时拆成几条记录，part 从 0 起
  hlc TEXT NOT NULL, time_source TEXT NOT NULL CHECK (time_source IN ('LOCAL','RELAY')),
  tx_json TEXT NOT NULL,            -- §5.8 事务记录
  stream TEXT NOT NULL, q INTEGER NOT NULL,          -- flush 时分配，提交后不再改变（换化身重编除外，§6.14.2）
  state TEXT NOT NULL CHECK (state IN ('PENDING','UPLOADED')),
  covered_at TEXT, created_at TEXT NOT NULL,
  UNIQUE (ltx, project_id, part), UNIQUE (project_id, stream, q)
);
CREATE INDEX ix_sync_outbox_pending ON sync_outbox(project_id, state, stream, q);

-- 收件：已接收的事务原文；暂存的留在这里。只属于当前空间（换钥切换时清空，§6.15.3）。
CREATE TABLE sync_inbox (
  project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  hlc TEXT NOT NULL, tx_json TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('RECEIVED','STAGED','APPLIED')),
  stage_reason TEXT CHECK (stage_reason IN ('FK','BASELINE','LEVEL','NUMBER','INCOMPLETE','MISSING_BLOCK')),
  missing_json TEXT, first_seen TEXT NOT NULL, last_try TEXT,
  PRIMARY KEY (project_id, stream, q)
) WITHOUT ROWID;

-- 每条流的水位与例外。
CREATE TABLE sync_streams (
  project_id TEXT NOT NULL, stream TEXT NOT NULL,
  received_q INTEGER NOT NULL DEFAULT 0, applied_q INTEGER NOT NULL DEFAULT 0,
  ever_p INTEGER NOT NULL DEFAULT 0,   -- 本机在当前空间读到过的任何一代清单里 cov[stream].p 的最大值（§6.9 回收 o/ 块的依据）
  PRIMARY KEY (project_id, stream)
) WITHOUT ROWID;
CREATE TABLE sync_applied_extra (project_id TEXT NOT NULL, stream TEXT NOT NULL, q INTEGER NOT NULL,
  PRIMARY KEY (project_id, stream, q)) WITHOUT ROWID;

-- L 单元的原始头版本（投影的输入）。
CREATE TABLE sync_heads (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  rev TEXT NOT NULL, base TEXT, cr TEXT,
  deleted INTEGER NOT NULL DEFAULT 0, mirror_json TEXT,   -- 完整镜像的 JCS 文本（大镜像也存全文）；删除为 NULL
  o_ref TEXT,                       -- 大镜像在云端的块地址列表（JSON），只用于按引用沿用（§6.8）
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;
-- M 单元（wia）每列的最大值。没有 rev。
CREATE TABLE sync_acts (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, mirror_json TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;
-- A 单元的全部事实（含没有物化进业务表的评审请求与提交，§4）。永不清理。
CREATE TABLE sync_rows (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, r TEXT NOT NULL, row_json TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 近 180 天见过的 L 版本元数据（冲突判定，§6.4）。
CREATE TABLE sync_versions (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, base TEXT, seen_at_ms INTEGER NOT NULL,
  PRIMARY KEY (project_id, unit_key, rev)
) WITHOUT ROWID;
CREATE INDEX ix_sync_versions_base ON sync_versions(project_id, unit_key, base);

CREATE TABLE sync_conflicts (
  id TEXT PRIMARY KEY,              -- §6.4 冲突 ID
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  lost_rev TEXT NOT NULL, won_rev TEXT NOT NULL, lost_json TEXT,
  source TEXT NOT NULL CHECK (source IN ('MERGE','REJOIN','REKEY','QUARANTINE')),
  publishable INTEGER NOT NULL CHECK (publishable = (source = 'MERGE')),   -- 只有合并冲突进检查点（R1-P1-11）
  detected_at_ms INTEGER NOT NULL, lost_hlc_ms INTEGER NOT NULL
);
CREATE INDEX ix_sync_conflicts_unit ON sync_conflicts(project_id, unit_key, detected_at_ms DESC);

-- A 单元 ack、ali 的本机物化（查询用；事实本身在 sync_rows）。
CREATE TABLE sync_conflict_acks (project_id TEXT NOT NULL, conflict_id TEXT NOT NULL, PRIMARY KEY (project_id, conflict_id)) WITHOUT ROWID;
CREATE TABLE sync_aliases (
  project_id TEXT NOT NULL, old_key TEXT NOT NULL, entity_type TEXT NOT NULL, entity_id TEXT NOT NULL,
  origin_site INTEGER NOT NULL, merged_at TEXT NOT NULL,
  src TEXT NOT NULL CHECK (src IN ('MERGE','RENUMBER')),
  PRIMARY KEY (project_id, old_key, entity_id)
) WITHOUT ROWID;

-- 重新加入与换钥的切面。
CREATE TABLE sync_reconcile (
  project_id TEXT NOT NULL, unit_key TEXT NOT NULL,
  cut_json TEXT, cut_deleted INTEGER NOT NULL DEFAULT 0,
  cloud_rev TEXT, state TEXT NOT NULL CHECK (state IN ('PENDING','TOUCHED','DONE')),
  PRIMARY KEY (project_id, unit_key)
) WITHOUT ROWID;
CREATE TABLE sync_quarantine (project_id TEXT NOT NULL, outbox_seq INTEGER NOT NULL, tx_json TEXT NOT NULL,
  quarantined_at TEXT NOT NULL, PRIMARY KEY (project_id, outbox_seq)) WITHOUT ROWID;

-- 范围关闭时记下的同步基线（ADR §8），不受 180 天清理影响。
CREATE TABLE sync_scope_baseline (project_id TEXT NOT NULL, unit_key TEXT NOT NULL, rev TEXT NOT NULL, digest TEXT NOT NULL,
  PRIMARY KEY (project_id, unit_key)) WITHOUT ROWID;

-- 「会话与时间线」的历史事件，只供时间线展示，不进 events。
CREATE TABLE sync_history_events (project_id TEXT NOT NULL, event_id TEXT NOT NULL, hlc TEXT NOT NULL, event_json TEXT NOT NULL,
  PRIMARY KEY (project_id, event_id)) WITHOUT ROWID;
-- 换钥时不在 B 里、来自别人的事件：留在本机时间线，但任何发布路径都不得带出（§6.15.3）。
CREATE TABLE sync_excluded_events (project_id TEXT NOT NULL, event_id TEXT NOT NULL, PRIMARY KEY (project_id, event_id)) WITHOUT ROWID;

-- 本机写过的领取文档（§6.12）。只属于当前空间。
CREATE TABLE sync_claims (
  project_id TEXT NOT NULL, work_item_id TEXT NOT NULL, doc_revision INTEGER,
  state TEXT NOT NULL CHECK (state IN ('HELD','UNCONFIRMED','RELEASING')),
  session_id TEXT, op_id TEXT, updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, work_item_id)
) WITHOUT ROWID;

-- 换钥日志（§6.15）。
CREATE TABLE sync_rekey (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  role TEXT NOT NULL CHECK (role IN ('INITIATOR','RETAINED')),
  step TEXT NOT NULL, old_space_id TEXT NOT NULL, new_space_id TEXT,
  revoked_site INTEGER NOT NULL,
  b_json TEXT,                      -- 发起方：冻结时的 B
  prepared_seq INTEGER,             -- 保留机器：准备阶段读到的最大发件 seq（§6.15.2）
  started_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
-- 发起方冻结时的快照，写完新空间后删除。
CREATE TABLE sync_rekey_snapshot (
  project_id TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('head','act','row','conf','vers','hev')),
  key TEXT NOT NULL, json TEXT NOT NULL,
  PRIMARY KEY (project_id, kind, key)
) WITHOUT ROWID;
```

### 3.2 新列

| 表                | 列                        | 类型与默认     | 用途                                                                     |
| ----------------- | ------------------------- | -------------- | ------------------------------------------------------------------------ |
| `projects`        | `home_site`               | `INTEGER` NULL | 原机器号；NULL = 从未同步                                                |
| `work_items`      | `assigned_site`           | `INTEGER` NULL | 指派到某台机器（ADR §3.4，状态组）                                       |
| `agent_sessions`  | `origin_site`             | `INTEGER` NULL | 创建会话的机器；NULL = 本机（ADR §3.6）                                  |
| `review_requests` | `parent_checklist_digest` | `TEXT` NULL    | §2.6 `ck_digest`；NULL 只出现在迁移前建的请求，按旧的本机 `version` 校验 |

### 3.3 触发器

建在迁移 `NNNN_multi_device_sync.sql` 里，下表每行一组；已发布的迁移不能改，表有变化要另写一个新迁移。每组是 `AFTER INSERT`、`AFTER UPDATE OF <监听列>`（`WHEN` 里逐列 `OLD.c IS NOT NEW.c`，任一为真），会被硬删的表另有 `AFTER DELETE`；三种都带公共条件：

```sql
WHEN … AND NOT EXISTS (SELECT 1 FROM sync_applying)
     AND EXISTS (SELECT 1 FROM sync_scope s WHERE s.project_id = <项目表达式> AND s.scope = <范围表达式>)
BEGIN INSERT INTO sync_dirty (project_id, unit_type, unit_id) VALUES (<项目表达式>, '<单元>', <身份表达式>); END;
```

（`NEW` / `OLD` 按触发器种类取。）

| 表                    | 单元                | 项目表达式       | 身份表达式                                                    | 监听列                                                       | 范围表达式                                                                                                                        | 删除             |
| --------------------- | ------------------- | ---------------- | ------------------------------------------------------------- | ------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------- | ---------------- |
| `projects`            | `prj`               | `NEW.id`         | `json_quote(NEW.id)`                                          | §4 `prj` 的复制列                                            | `'base'`                                                                                                                          | —                |
| `objectives` 等单表   | §4 对应单元         | `NEW.project_id` | `json_quote(NEW.id)`                                          | §4 该单元的复制列                                            | `'base'`；`records` 用 `CASE WHEN NEW.scope = 'REVIEW_AUDIT' THEN 'base' ELSE 'records' END`；`ho`、`pup`、`sesx` 用 `'sessions'` | —                |
| `work_items`          | `wic`、`wis`、`wia` | `NEW.project_id` | `json_quote(NEW.id)`                                          | 各单元自己的复制列（三组各一个触发器）                       | `'base'`                                                                                                                          | —                |
| `agent_sessions`      | `ses`、`sesx`       | `NEW.project_id` | `json_quote(NEW.id)`                                          | 各自的复制列                                                 | `ses`：`'base'`；`sesx`：`'sessions'`                                                                                             | —                |
| `review_requests`     | `rr`                | `NEW.project_id` | `json_quote(NEW.id)`                                          | 只有 INSERT（只增）；另有 `rrn` 监听 `local_no`              | `'base'`                                                                                                                          | —                |
| `review_submissions`  | `rs`                | `NEW.project_id` | `json_quote(NEW.id)`                                          | 只有 INSERT；另有 `rsn` 监听 `local_no`                      | `'base'`                                                                                                                          | —                |
| `progress_updates`    | `pu`                | `NEW.project_id` | `json_quote(NEW.id)`                                          | 只有 INSERT                                                  | `'base'`                                                                                                                          | —                |
| `work_item_relations` | `rel`               | `NEW.project_id` | `json_array(NEW.source_id, NEW.target_id, NEW.relation_type)` | `created_at` 与身份列（原地改端点时新旧两条都标，迁移 0012） | `'base'`                                                                                                                          | 是               |
| `work_item_shelf`     | `shf`               | `NEW.project_id` | `json_quote(NEW.work_item_id)`                                | 全部列（迁移 0013）                                          | `'base'`                                                                                                                          | 删除是「拿回来」 |
| `knowledge_entries`   | `kb`                | `''`             | `json_quote(NEW.slug)`                                        | `head_revision`、`archived`                                  | `'kb'`                                                                                                                            | —                |
| `events`              | `$ev`               | `NEW.project_id` | `json_quote(NEW.id)`                                          | 只有 INSERT                                                  | `'base'`                                                                                                                          | —                |

- **知识**：知识保存先 upsert `knowledge_entries`（新的 `head_revision`），再插 `knowledge_revisions`（`service/src/knowledge.rs:355-364`）；归档只改头表（`:710`）。触发器挂在头表上就够：flush 在事务末尾读「头表 + 头修订的 snapshot」组成镜像，那时修订行已经在了。`knowledge_revisions` 不挂触发器。
- **slug 守卫**：另有一个 `BEFORE UPDATE OF slug ON knowledge_entries`，在 `OLD.slug IS NOT NEW.slug`、不在应用中、知识库范围在捕获时 `RAISE(ABORT, 'SLUG_SYNCED')`；服务层把这个错误翻译成 `VALIDATION_ERROR`（`reason: "SLUG_SYNCED"`，§4）。服务层先检查并给出友好的 `fix`，触发器只是最后一道。
- **身份表达式**：`json_quote` 对字符串的输出与 JCS 一致，`json_array` 对纯字符串数组的输出也一致，已用向量核对（§10.0）。
- 守卫②（ADR §14）：§4 列出的每张表、每个复制列都有触发器；列表外的列没有；测试在打开的库上逐个核对触发器与单元清单一致。

### 3.4 连接钩子

store 每打开一个读写连接就注册（`rusqlite` 的 `hooks` 特性已开，`store/Cargo.toml:12`）：

```text
conn_flag: Cell<bool>                // 只属于这个连接
update_hook(op, db, table, rowid):   if table == "sync_dirty" && op == INSERT: conn_flag = true
rollback_hook():                     conn_flag = false; 清空本事务的 TxState（§6.1.2）
commit_hook() -> bool:               if conn_flag { conn_flag = false; return true /* 否决提交，随后触发 rollback_hook */ }
                                     清空 TxState; return false
sync::flush 成功后:                   conn_flag = false
```

钩子里不得执行 SQL。验收：「标脏后回滚 → 下一笔无同步变化的事务提交成功」。

## 4. 同步单元逐列清单

「合并」：**L** = 取 rev 较大的版本（整个镜像）；**M** = 每列取最大（字符串按字典序，NULL 最小）；**A** = 只增集合，按身份去重；每条事实带创建它的 rev（`r`），不再改变。「范围」：`base` = 任务与进度（必选），`records`、`kb`、`sessions` 见 ADR §8。未列出的列一律不复制，守卫核对。

| 代码   | 表                    | 身份                                    | 合并 | 复制列                                                                                                                                                                                                                                                          | 范围                                           | 物化要点                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ------ | --------------------- | --------------------------------------- | ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `prj`  | `projects`            | `id`                                    | L    | `name`、`description`                                                                                                                                                                                                                                           | base                                           | 本机行由订阅建（§6.14.1），只更新这两列                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `obj`  | `objectives`          | `id`                                    | L    | `local_no`、`title`、`description`、`definition_of_done_json`、`status`、`weight`、`created_at`                                                                                                                                                                 | base                                           | 可编号（`objective`）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `ms`   | `milestones`          | `id`                                    | L    | `local_no`、`objective_id`、`title`、`description`、`planned_start_date`、`target_date`、`status`、`weight`、`sort_key`、`created_at`                                                                                                                           | base                                           | 可编号（`milestone`）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `wic`  | `work_items` 内容组   | `id`                                    | L    | `local_no`、`parent_id`、`objective_id`、`milestone_id`、`type`、`title`、`description`、`acceptance_json`、`priority`、`sort_key`、`target_date`、`weight`、`verification_required`、`created_by_agent_id`、`created_by_session_id`、`created_at`              | base                                           | 可编号（`work_item`）。新建行时状态组列取 `wis` 头版本，没有就整事务暂存                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `wis`  | `work_items` 状态组   | `id`                                    | L    | `status`、`phase`、`waiting_on`、`started_at`、`completed_at`、`assignee_agent_id`、`claimed_by_session_id`、`claim_lease_until`、`reported_progress`、`blocked_reason`、`waiting_for`、`cancel_reason`、`duplicate_of_id`、`superseded_by_id`、`assigned_site` | base                                           | 本机行存投影后的值（§6.5）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `wia`  | `work_items` 活动时间 | `id`                                    | M    | `ever_claimed_at`、`last_started_at`、`last_session_closed_at`、`last_evidence_at`                                                                                                                                                                              | base                                           | 没有 rev 竞争，不产生冲突                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `ck`   | `checklist_items`     | `id`                                    | L    | `work_item_id`、`title`、`kind`、`status`、`weight`、`evidence_required`、`evidence_json`、`created_at`                                                                                                                                                         | base                                           | —                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `rel`  | `work_item_relations` | `[source_id, target_id, relation_type]` | L    | `created_at`                                                                                                                                                                                                                                                    | base                                           | 删除是墓碑（`d = 1`）；与 `shf` 是仅有的会被硬删的两张表（`service/src/work/patch.rs:1263`、`:1304`）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `shf`  | `work_item_shelf`     | `work_item_id`                          | L    | `work_item_id`、`state`、`source`、`at`、`until`                                                                                                                                                                                                                | base                                           | 拿回来是墓碑（`d = 1`）。落库对方的修改时「一动就回来」的触发器照常触发，之后以 `apply/shelf.rs` 为准：任务改了、开了工、受阻、等待、送验、勾了检查项、单独记了进度（事件带 `worked`）、用户回复了，它和上面各层算动了，随操作带的说明、收工留的话、做完一个子任务不往上算；动静比搁置晚、又不是和搁置同一条记录过来的，回来；原样重发的检查项不算动静，墓碑的版本取那次动静的时间；其余放回去。跟着别的任务一起搁置（事件 `work.shelved` 说的不是它）、领着它的会话却在收到的这台上在线的，照收到之前的样子放回去并发出去，版本是那次搁置之后第二格（第一格留给它到日子自己回来）：会话在不在线只有这台知道。版本取搁置的时间：程序自己搁置、拿回来的，算在本机知道的最后一次动静之后一格；退出期间和升级补发的，按行上的 `at`。交接一律发墓碑 |
| `blk`  | `blockers`            | `id`                                    | L    | `local_no`、`work_item_id`、`severity`、`title`、`detail`、`waiting_for`、`status`、`actor`、`created_at`、`resolved_at`                                                                                                                                        | base                                           | 可编号（`blocker`）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `pu`   | `progress_updates`    | `id`                                    | A    | 全部列（`project_id` 除外）                                                                                                                                                                                                                                     | base                                           | 已存在就跳过                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `rr`   | `review_requests`     | `id`                                    | A    | `review_work_item_id`、`parent_work_item_id`、`parent_checklist_id`、`parent_checklist_digest`、`expected_candidate_hashes_json`、`created_by_agent_id`、`created_by_session_id`、`created_at`、`op_id`                                                         | base                                           | 事实全部进 `sync_rows`；业务表每个 REVIEW 任务只物化一条（见下方「评审请求与提交」）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `rrn`  | `review_requests`     | `id`                                    | L    | `local_no`                                                                                                                                                                                                                                                      | base                                           | 编号单元，可编号（`review_request`）；新建时与 `rr` 同一事务                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `rs`   | `review_submissions`  | `id`                                    | A    | `request_id`、`verdict`、`reviewed_hashes_json`、`evidence_json`、`record_id`、`reviewer_agent_id`、`reviewer_session_id`、`created_at`、`op_id`                                                                                                                | base                                           | 事实全部进 `sync_rows`；业务表每个请求只物化一条                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `rsn`  | `review_submissions`  | `id`                                    | L    | `local_no`                                                                                                                                                                                                                                                      | base                                           | 编号单元，可编号（`review_submission`）；新建时与 `rs` 同一事务                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `rec`  | `records`             | `id`                                    | L    | `local_no`、`kind`、`title`、`summary`、`detail`、`importance`、`status`、`supersedes_id`、`scope`、`work_item_id`、`actor`、`created_at`、`source_type`、`source_actor_id`、`source_session_id`、`source_ref`、`topic`、`subject_key`、`op_id`                 | `scope = 'REVIEW_AUDIT'` 为 base，其余 records | 可编号（`record`，D 与 R 共用）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `agt`  | `agents`              | `id`（Agent 名）                        | L    | `display_name`、`client_kind`、`capabilities_json`、`created_at`                                                                                                                                                                                                | base（被引用时补发）                           | —                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `ses`  | `agent_sessions` 存根 | `id`                                    | L    | `agent_id`、`role`、`origin_site`、`started_at`、`closed_at`                                                                                                                                                                                                    | base                                           | 只由 `origin_site` 那台机器写。见下方「会话」                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `sesx` | `agent_sessions` 其余 | `id`                                    | L    | `parent_session_id`、`thread_id`、`cwd`、`git_branch`、`work_state`、`current_work_item_id`、`predecessor_session_id`、`retirement_reason`、`close_reason`                                                                                                      | sessions                                       | 同上                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `ho`   | `handoffs`            | `id`                                    | L    | `work_item_id`、`from_session_id`、`to_agent_id`、`to_session_id`、`summary`、`next_action`、`created_at`、`acknowledged_at`、`ack_by_session`                                                                                                                  | sessions                                       | `checkpoint_sequence` 物化时填本机当前项目序号                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `pup`  | `project_updates`     | `id`                                    | L    | `health`、`summary`、`completed_json`、`risks_json`、`next_json`、`status`、`actor`、`published_at`、`created_at`、`op_id`、`evidence_json`、`session_id`                                                                                                       | sessions                                       | `from_sequence`、`to_sequence` 填本机当前值                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `kb`   | 知识条目              | slug                                    | L    | `{snapshot, archived}`，`snapshot` 是头修订的 snapshot 去掉 `id`、`revision`、`revisionId`，另加 `origin_id`                                                                                                                                                    | kb                                             | 见下方「知识」                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `ack`  | 冲突确认              | 冲突 ID                                 | A    | —                                                                                                                                                                                                                                                               | base                                           | `sync_conflict_acks`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `ali`  | 改号对照              | `[old_key, entity_id]`                  | A    | `entity_type`、`origin_site`、`merged_at`、`src`                                                                                                                                                                                                                | base                                           | `sync_aliases`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |

`version`、`updated_at`、`computed_progress`、`progress_source`、`heartbeat_at`、git 细节、`client_identity`、`connection_state`、`checkpoint_sequence`、各 `*_version` 展示列都不复制。

**评审请求与提交（澄清 ADR §1.1、§2.5，R1-P1-02、R1-P1-03）**：

- 两张表各有一个非主键唯一约束：`review_requests` 的 `UNIQUE (project_id, review_work_item_id)`（`0001_schema_v1.sql:413`），`review_submissions` 的 `UNIQUE (project_id, request_id)`（`:429`）。本机写入会先检查（`service/src/work/review.rs:311-318`），但两台离线机器可以各自为同一个 REVIEW 任务建请求、各自为同一个请求提交，所以同步层不能把它们当普通的只增行直接插入。
- **事实与物化分开**：请求与提交都是不可变的**事实**（A 单元），全部保存在 `sync_rows`，永不清理；每条事实的 `r` 是它被创建那次写入的 rev，之后不变。编号是独立的 `rrn`、`rsn` 单元，**改号只写编号单元，不改变事实的 `r`**，所以改号不会改变任何裁决的先后。
- **物化**（确定性，与到达顺序无关）：
  - 每个 REVIEW 任务只物化 `r` 最大的那条请求事实（生效请求）；
  - 每个生效请求只物化它名下 `r` 最大的那条提交事实（生效提交）；
  - 生效者变了，就在 `sync_applying` 下重新物化这个 REVIEW 任务的整组行：删掉旧的提交行与请求行，插入新的生效请求与它的生效提交（`review_submissions.request_id` 引用 `review_requests`，`0001_schema_v1.sql:430`，所以请求换了，它名下的提交行必须同事务一起换；外键是 `DEFERRABLE INITIALLY DEFERRED`，提交时一致即可）。除此之外没有别的表引用这两张表。不是生效者的事实只在 `sync_rows` 里，界面在「历史版本」里列出，标「未生效」；它们的审计记录（`records`，`scope = 'REVIEW_AUDIT'`）照常保留。
  - 每次提交都同事务写一次父检查项（ADR §2.5）。检查项本身按 L 取较新，与「`r` 最大的提交」一致：两者在同一写入里、用同一个 hlc。
- **投影用的「最新裁决」**（§6.5 第 ① 步）：对检查项 K，在**全部**提交事实里（不论所属请求是否生效）取「所属请求事实的 `parent_checklist_id = K`」且 `r` 最大的那条。它与检查项的头版本来自同一次写入，所以裁决和检查项不会分叉。
- **迁移前的请求**（`parent_checklist_digest IS NULL`，绑定的是不复制的本机 `version`）：项目第一次发布或合并时，在同一个本地事务里给每个这类请求补上摘要：本机检查项的 `version` 仍等于请求记下的 `parent_checklist_version` → 填当前 `ck_digest`；不等 → 填 `"STALE"`（任何内容摘要都不等于它，批准一律视为针对旧版本）。补完再上传。所以同步中的请求事实都带摘要，远端不需要也不使用 `version`。

**唯一约束审计**：复制表上的非主键唯一约束与处理方式。新增唯一约束的迁移必须在这张表里加一行，守卫比对 schema。

| 约束                                                       | 处理                                                                                                                                                                                                                                                                          |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 各可编号表 `UNIQUE (project_id, local_no)`                 | 编号相撞规则（§6.7.2）；物化前检查，`NUMBER` 暂存                                                                                                                                                                                                                             |
| `review_requests UNIQUE (project_id, review_work_item_id)` | 每个 REVIEW 任务只物化生效请求（上文）                                                                                                                                                                                                                                        |
| `review_submissions UNIQUE (project_id, request_id)`       | 每个请求只物化生效提交（上文）                                                                                                                                                                                                                                                |
| `review_submissions UNIQUE (project_id, record_id)`        | 每条提交有自己新建的审计记录，ID 不会重复                                                                                                                                                                                                                                     |
| `work_items UNIQUE (project_id, source_quick_id)`          | `source_quick_id` 指向不同步的本机快速任务，**不复制**：远端**新建**的行物化为 NULL；更新已有行时保留本机的值（本机提升快速任务靠它找到已建任务，`service/src/quick.rs:283-312`）；换钥重建时本机行的这一列原样保留（WI-09 验收）。克隆后两台各自提升同一条快速任务也不会冲突 |
| `knowledge_entries.slug UNIQUE`                            | slug 就是单元身份，一个 slug 只物化一条                                                                                                                                                                                                                                       |
| `knowledge_entries.id`、`knowledge_revisions.revision_id`  | 本机生成；`origin_id` 已被占用时另生成（下文「知识」）                                                                                                                                                                                                                        |
| `projects.code UNIQUE`                                     | 代码不复制，订阅与合并时处理（ADR §5）                                                                                                                                                                                                                                        |
| `events UNIQUE (project_id, id)`                           | 事件 ID 去重（§6.2）                                                                                                                                                                                                                                                          |

**会话**：镜像里的 `origin_site` 取本机行的值，本机行为 NULL（本机会话）时写本机的 site；物化时 `origin_site` 等于本机 site 就存 NULL（重新加入、换钥重建后自己的会话回到本机，仍算本机会话）。存根 `ses` 与其余列 `sesx` 分成两个单元，「会话与时间线」关着时只发存根，打开时再发 `sesx`，两者都取较新，互不覆盖。在别的机器上物化时，不复制的 NOT NULL 列取：`work_state` = `sesx` 有值时取它，否则 `'IDLE'`；`connection_state` = `closed_at` 非空时 `'CLOSED'`，否则 `'ONLINE'`；`updated_at` = `closed_at` 或 `started_at`；`git_available = 0`。别机会话的在线状态以设备文档为准（ADR §3.6）；占位的 `connection_state` **不是**在线事实。

**远端会话的处理（R1-P2-01）**：不能一律给查询加 `origin_site IS NULL`——LEFT JOIN 加了过滤后，远端持有者会变成「查不到会话」，下游如果把它当成 stale 或无人持有，又是另一种错误。按用途分三类，WI-05 逐处落实并各配用例：

| 类别                                                                               | 规则                                                                                                                                        | 已知位置（`service/src/` 下）                                                                                                                                                                                                                                                                                                 |
| ---------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 本机身份与生命周期（接回、接续、ACK、rebind、续租、关闭、扫描、评审身份、lineage） | 只认 `origin_site IS NULL` 的会话；远端会话不能成为本机可写会话、不被续租、不被扫描器关闭、不参与 lineage                                   | `session.rs:522`、`:699`、`:724`、`:739`、`:765`、`:799`、`:824`、`:847`、`:916`、`:923`、`:1594`、`:1627`、`:1635`、`:1967`、`:2016`、`:2032`、`:2084`；`rebind.rs:64`、`:96`、`:243`；`work/core.rs:490`、`:495`；`work/review.rs:412`、`:419`；`lineage.rs:19`、`:29`；`resolve.rs:127`；`read/scope.rs:38`、`:75`、`:110` |
| 远端状态展示（会话列表与详情、在线数、执行详情、brief 的身份与交接）               | 远端会话显示来源机器；在线与 last_seen 取设备文档，不取占位列                                                                               | `read/views.rs:569`、`:599-602`；`read/lists.rs:769`；`ui/projects.rs:434`；`ui/work.rs:484`、`:496`；`read/brief.rs:216`、`:262`、`:483`、`:1315`                                                                                                                                                                            |
| 跨机器领取与推荐（stale、对账、next）                                              | 领取指向远端会话 = 「别机持有」，按 ADR §3.3、N5 处理（租约过期才可写；`stale` 标出别机的名字），不得解释为「会话不存在」或「Agent 仍在线」 | `read/brief.rs:341`；`read/reconcile.rs:259`、`:362`、`:372`                                                                                                                                                                                                                                                                  |

`store/src/package.rs:1520`（导入时关闭会话）与 `store/src/restore.rs:639`（恢复修正）只作用于尚未订阅的新项目或已被 N7 拒绝的范围，不加过滤，由守卫核对这两个前提。

**知识（澄清 ADR §1.1）**：

- 单元身份是 slug。物化时，本机没有这个 slug 的条目就新建，**条目 ID 优先用镜像里的 `origin_id`**（本机已有同 ID 时才另生成），所以在没有并发新建同一 slug 的情况下，各机器的条目 ID 相同，Agent 照抄的 ID 能用。
- 应用较新的版本：在本机追加一条修订并设为头；较旧的版本作为非头修订追加（ADR D6）。
- **知识库同步打开时，改已有条目的 slug 被拒绝**：返回 `VALIDATION_ERROR`，`details.reason: "SLUG_SYNCED"`，`fix`：「新建一个 slug 为 Y 的条目，再归档旧条目」。理由：slug 是单元身份，改 slug 等于删一个单元、建另一个，而知识修订不能删（`0001_schema_v1.sql:172-175`），删掉的 slug 在别的机器上无法与本机得到相同的可见状态。这是兼容合同「开启中」一行新增的一项（ADR §12）。

**引用闭包**（ADR §2.1）：flush 对每个镜像检查下列引用；目标单元不在 `sync_known` 时，把目标的当前镜像作为同一事务的 op 一起发出。

| 单元        | 引用                                                                                                                                |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| `ms`        | `objective_id` → `obj`                                                                                                              |
| `wic`       | `parent_id` → `wic`、`objective_id` → `obj`、`milestone_id` → `ms`、`created_by_agent_id` → `agt`、`created_by_session_id` → `ses`  |
| `wis`       | `duplicate_of_id`、`superseded_by_id` → `wic`；`assignee_agent_id` → `agt`；`claimed_by_session_id` → `ses`                         |
| `ck`、`blk` | `work_item_id` → `wic`                                                                                                              |
| `pu`        | `work_item_id` → `wic`；`session_id` → `ses`（没有数据库外键，只补发不暂存）                                                        |
| `rel`       | `source_id`、`target_id` → `wic`                                                                                                    |
| `shf`       | `work_item_id` → `wic`                                                                                                              |
| `rr`        | `review_work_item_id`、`parent_work_item_id` → `wic`；`parent_checklist_id` → `ck`；`created_by_session_id` → `ses`；同事务带 `rrn` |
| `rs`        | `request_id` → `rr`；`record_id` → `rec`；`reviewer_session_id` → `ses`；同事务带 `rsn`                                             |
| `rec`       | `supersedes_id` → `rec`；`work_item_id` → `wic`                                                                                     |
| `ses`       | `agent_id` → `agt`                                                                                                                  |
| `sesx`      | `parent_session_id`、`predecessor_session_id` → `ses`；`current_work_item_id` → `wic`                                               |
| `ho`        | `work_item_id` → `wic`；`from_session_id`、`to_session_id`、`ack_by_session` → `ses`；`to_agent_id` → `agt`                         |
| `pup`       | `session_id` → `ses`                                                                                                                |

`wic` 被补发时，同时补发它的 `wis`（新建行需要两组）。闭包是递归的：补发的镜像同样检查引用。

**外键检查**（暂存判断，§6.2）在**原始状态层**做（`sync_heads` 里未删除的头版本，或 `sync_rows` 里的事实），不看业务表：未生效的评审请求只在事实层，它名下迟到的提交照样能被接收（R2-P1-03）。业务表的外键一致由物化保证（只物化生效请求名下的生效提交）。检查的引用就是这张表里有数据库外键的那些（`0001_schema_v1.sql` 里 `REFERENCES` 的列）；`assignee_agent_id`、`claimed_by_session_id` 没有数据库外键，缺了不暂存，投影按「会话未知」处理（§6.5）。

## 5. 线上格式

所有文档的 `data` 都是 §5.1 的加密信封；下面写的是**解密后的明文 JSON**。字段名短是为了省片数。每种文档的明文带 `"v": 1` 与 `"k": 种类`；读取方遇到 `v` 不认识时按 §6.17 处理，遇到同 `v` 下不认识的字段**保留**在 `x`（可变文档重写时原样带回），不报错。

### 5.1 密钥与信封 v2

- 空间密钥：32 个随机字节，base64url。派生与手机协议相同，只换 salt：`HKDF-SHA256(secret, salt = "atm-desk/v1", info = "aead" | "names", 32 字节)`（手机是 `atm-sync/v1`，`sync-protocol/src/crypto.rs:22`）。
- 加密：与手机协议相同（明文超过 1 KiB 先 raw deflate level 6，AES-256-GCM，12 字节随机 IV，AAD = 逻辑键的 UTF-8；`crypto.rs` 的 `seal_bytes`）。
- **信封 v2**（只在机器空间用）：第 0 片在逻辑键本身，是提交点，`{"v":2,"kid","iv","z","n","d","c"}`，字段含义同 v1（`sync-protocol/src/envelope.rs:20-45`）；第 i 片（1 ≤ i < n）在 **`<逻辑键>.<d>.<i>`**，内容 `{"v":2,"d","i","c"}`。`d` = hex(SHA-256(完整密文)) 前 16 位。
  - 与 v1 的唯一区别是分片键带 `d`：竞争同一逻辑键的两个写者各写各的分片，不会互相覆盖（ADR §7.2）。
  - 写入：先写全部 `i ≥ 1` 的分片（CAS 0），最后写第 0 片（不可变对象 CAS 0；可变文档按修订号 CAS）。读取：读第 0 片 → 按它的 `d` 读分片；读不到或 `d` 不符 → `OBJECT_INCOMPLETE`，稍后重读。
  - **大小按最终序列化后的完整明文判断**（R2-P1-06）：可变文档整体明文不超过 `MUTABLE_MAX_PLAINTEXT`，就一定是单片；不可变对象整体明文不超过 `OBJECT_MAX_PLAINTEXT`，就一定不超过 48 片。「整体」包括外壳字段与字符串转义，构造对象时按序列化后的实际字节数判断，不按内部载荷估算。理由：raw deflate 对任何输入的膨胀不超过每 16 KiB 5 字节加常数，GCM 只加 16 字节标签，base64url 是 4/3：114,688 字节明文封装后不超过约 153,200 字符（< 160,000）；4 MiB 明文不超过约 5.6 M 字符（< 48 × 160,000 = 7.68 M）。所以写入方在 flush 与组批时只看明文长度，**不会在上传时才发现超限**（R1-P1-06）。
- 中继 `data` 上限 256 KiB（`apps/relay/src/limits.ts:31-32`），一片 160,000 字符的信封远在其下。

### 5.2 配对码 `atmd1:`

`atmd1:` + base64url(UTF-8(JSON))，字段按下面的顺序写（与手机的 `pairing.rs` 同一写法）：

```json
{
  "v": 1,
  "u": "https://relay.example.com",
  "a": "atm-desk",
  "t": "<中继 token>",
  "s": "<spaceId>",
  "k": "<b64url 空间密钥>",
  "n": "台式机",
  "x": 1765400000000
}
```

- `x` 是过期时间（Unix 毫秒，生成时 + `PAIRING_TTL`）。过期返回 `PAIRING_CODE_EXPIRED`；它只防误用旧码，不是安全边界（ADR §10）。
- **严格**：多出或缺少字段、`v ≠ 1` 一律 `PAIRING_CODE_INVALID`。电脑的手机入口只收 `atm1:`，多机入口只收 `atmd1:`，收到另一种时返回 `PAIRING_CODE_WRONG_PURPOSE`（界面写明「这是手机配对码」或反之）。旧手机解析器遇到 `atmd1:` 在前缀检查就拒绝（`packages/sync-protocol/src/pairing.ts:57`）。
- 中继地址规范化沿用 `normalize_relay_url`（`sync-protocol/src/pairing.rs:18-40`）。

### 5.3 名册 `<D>/roster`

可变，单片，严格 CAS。

```json
{
  "v": 1,
  "k": "roster",
  "level": 1,
  "nextSite": 3,
  "sites": [
    {
      "site": 0,
      "dev": "pc-0123456789ab",
      "name": "台式机",
      "min": 1,
      "max": 1,
      "app": "3.4.0",
      "inc": "9f3c2a7b10e4d5c6",
      "joined": "2026-12-10T08:00:00.000Z"
    },
    {
      "site": 1,
      "dev": "pc-…",
      "name": "笔记本",
      "min": 1,
      "max": 1,
      "app": "3.4.0",
      "inc": "…",
      "joined": "…",
      "revoked": "2026-12-20T…"
    }
  ]
}
```

- `nextSite` 只增；新机器在一次 CAS 里取 `site = nextSite`、写 `nextSite + 1`、登记自己并按 §6.17 选定 `level`。`nextSite > MAX_SITE` 时拒绝加入（`ROSTER_FULL`）。
- `sites` 最多 `ROSTER_MAX_ENTRIES` 条（含已撤销的）。满了拒绝加入，提示换钥（换钥时新空间的名册只带未撤销的机器，§6.15）。
- `name` 1～32 个字符，同一名册里不区分大小写唯一（`assign_to` 按名字找机器，ADR §3.4）。
- `inc` 是该机器当前进程的化身；进程启动时 CAS 改写（克隆检测，§6.14.3）。
- `want`（可选）：`{"min": m, "max": n}`，该机器的程序已经改成这个支持范围、但还没生效（§6.17）。生效的仍是 `min`、`max`。

### 5.4 设备文档 `<D>/dev/<deviceId>`

可变，单片，只由该机器写，每 `DEVICE_DOC_EVERY` 写一次（内容没变也写，用中继 `updated_at` 判断在线）。

```json
{
  "v": 1,
  "k": "dev",
  "site": 1,
  "inc": "…",
  "applied": { "<P>": { "0000.9f3c…": 120, "0001.77ab…": 45 } },
  "want": [{ "p": "<P>", "u": "wic|\"01J…\"" }]
}
```

- `applied`：本机每个已订阅项目（知识库的键是 `kb`）每条流的**连续已应用前缀**（§6.9 回收判断用）。
- `want`：「请求补发」（ADR §2.3 人工出口 2）。任何在线机器看到自己持有的单元被请求，就把它的当前镜像作为一次闭包补发（rev 不变，§6.1.4）。请求方收到后从 `want` 删除。最多 100 条，多出的不登记并提示。

### 5.5 代码占位 `<D>/code/<C>`

不可变（CAS 0）：`{"v":1,"k":"code","project":"<project_id>","code":"ATM"}`。发布项目时写；同代码已存在且 `project` 不同 → 合并或改名（ADR §5.2）。

### 5.6 项目清单 `<D>/p/<P>/m`

可变，单片：`{"v":1,"k":"m","id":"<project_id>","code":"ATM","home":0,"deleted":false}`。原机器 CAS 0 新建；之后只有「从云端删除项目」改 `deleted`。

### 5.7 检查点清单 `<D>/p/<P>/cm`（知识库：`<D>/kb/cm`）

可变，**单片**，严格 CAS。

```json
{
  "v": 1,
  "k": "cm",
  "gen": 42,
  "rg": 39,
  "level": 1,
  "by": 1,
  "at": "2026-12-10T08:00:00.000Z",
  "cov": { "0000.9f3c2a7b10e4d5c6": { "p": 1200, "x": [1203, 1207] }, "0001.77ab…": { "p": 45 } },
  "parts": [
    {
      "t": "wic",
      "pre": "",
      "a": "<A>",
      "h": "<sha256 明文 hex>",
      "n": 812,
      "b": 401233,
      "o": ["<A>"]
    }
  ],
  "policy": { "gen": 3, "records": true, "sessions": false },
  "T": 1756684800000,
  "maxNo": { "0": { "work_item": 1290, "record": 77 }, "1": { "work_item": 14 } },
  "rekey": null
}
```

- `rg`：这个空间里最近一次从 `cov` 删掉流的那一代（§6.8），`0 ≤ rg ≤ gen`；新空间第一代为 0。读取方据此判断本机是否错过了退休流（R3-P1-01）。
- `cov`：覆盖集合（§6.8 判断）。`x` 省略表示空；`x` 里的值严格大于 `p`、升序、不重复。
- `parts`：分区列表（§5.10），按 `(t, pre)` 排序且两两不重叠（一个前缀不得是另一个的前缀）。`a` 是对象地址（随机，§2.9），`h` 是明文 SHA-256，`n` 条目数，`b` 明文字节数，`o` 是这个分区引用的全部外置块地址（大镜像与大事件载荷，§5.11，回收用）。
- `policy`：范围策略与策略世代（ADR §8，N6）；知识库的 `cm` 没有这个字段。
- `T`：历史清理水位（Unix 毫秒，只前进，§6.11）。
- `maxNo`：各编号段已用的最大 `n`（键是十进制 site，值按计数器名），只增（§6.7）。
- `rekey`：换钥后新空间清单里的 B 引用（§5.12），切换完成后置 `null`。
- 大小：明文不超过 `MUTABLE_MAX_PLAINTEXT`（于是封装后是 1 片）。超过 `MUTABLE_SOFT_PLAINTEXT` 时，下一次检查点优先做流退休（§6.9）；超过上限时拒绝发布并报 `CHECKPOINT_MANIFEST_FULL`（设置页提示，本机写入不受影响）。`rekey` 只放引用，B 本体不在清单里，所以 B 的大小不影响清单（R6-P2-03）。

### 5.8 事务记录与批 `<D>/p/<P>/b/<stream>/<q0>`

```json
{
  "v": 1,
  "k": "b",
  "s": "0001.77ab…",
  "from": 46,
  "to": 48,
  "txs": [
    {
      "q": 46,
      "hlc": "0193f5c2a1b20000",
      "ltx": "<16 字节 hex>",
      "part": 0,
      "parts": 1,
      "ops": [
        {
          "t": "wic",
          "id": "01J…",
          "r": "<rev>",
          "b": "<rev>|null",
          "cr": "<rev>",
          "v": { "local_no": 2000012, "title": "…" }
        },
        { "t": "rel", "id": ["01A…", "01B…", "BLOCKS"], "r": "<rev>", "b": "<rev>", "d": 1 },
        { "t": "wia", "id": "01J…", "m": { "last_evidence_at": "2026-12-10T08:00:00.000Z" } },
        { "t": "pu", "id": "01K…", "r": "<rev>", "a": { "work_item_id": "01J…", "summary": "…" } },
        {
          "t": "wic",
          "id": "01J…",
          "r": "<rev>",
          "b": null,
          "cr": "<rev>",
          "o": [0, 1],
          "h": "<sha256>"
        }
      ],
      "ev": [
        {
          "id": "01K…",
          "type": "work.started",
          "actor_type": "AGENT",
          "actor_id": "codex",
          "session_id": "…",
          "aggregate_type": "WORK_ITEM",
          "aggregate_id": "01J…",
          "correlation_id": null,
          "payload": {},
          "created_at": "…",
          "op_id": "…"
        }
      ],
      "crit": [],
      "pv": 1
    }
  ]
}
```

- 一个事务记录只属于一个项目（或知识库）。一个 SQLite 写事务改了几个项目，就在每个项目各写一条（或几条）记录，共用 `ltx`、`hlc`，各自在本项目的流里分配 `q`，在同一个本地事务里提交（R1-P1-05；现有跨项目写事务见 `service/src/session.rs:2008-2054` 的超时扫描）。**跨项目的原子性不是线上保证**：接收方逐项目、逐记录应用；项目之间没有外键，所以不会因此出现非法状态。
- op 的形状由单元的合并方式决定：**L** 有 `r`、`b`，可编号单元有 `cr`，镜像在 `v`（或删除 `d: 1`，或大镜像 `o` + `h`，§5.11）；**M** 只有 `m`（列 → 值）；**A** 有 `r`（事实的创建 rev）与 `a`（整行）；A 单元的事实同样可以外置，写 `o` + `h` 替代 `a`（两者互斥），规则与 L 的大镜像相同：事实整行的 JCS 文本超过 `LARGE_MIRROR_BYTES` 就外置（§5.11）。补发的 op 另带 `fw: 1`（§6.1.4）；`fw` 不进摘要。
- `ev` 是本事务在写入方产生的 `events` 行，`id` 是写入方首次提交时生成的 ULID（`store/src/events.rs:88`、`:263-268`），重编进新化身的流时不变；`payload` 是解析后的 JSON，接收方写入时补 `"site"`。
- `pv`：写入方写这个事务时的空间协议等级；`crit`：这个事务用到的、高于等级 1 的必需能力名（等级 1 没有，恒为空）。
- **拆分在 flush 时决定，不在上传时**（R1-P1-06、R2-P1-06）：flush 先把 op 按业务行分组（同一行的组合单元 `wic`/`wis`/`wia`、`rr`/`rrn`、`rs`/`rsn` 在一组，物化时要一起出现，§6.2），再按组的顺序往记录里放，**每放一组就按序列化后的整条记录计算大小**，超过 `RECORD_MAX` 就另起一条；事件按 `seq` 顺序接在后面，同样逐个计算，放不下就另起一条（一条记录可以只有事件）。各条记录用同一个 `hlc`、在流里占连续的 `q`（`part = 0, 1, …`，`parts` 是总数）。一组最多三个 op，每个 op 的镜像不超过 `LARGE_MIRROR_BYTES`（超过就外置，§5.11）；事件同样：单个事件序列化后超过 `LARGE_MIRROR_BYTES` 就把它的 `payload` 外置（§5.11），记录里只留外壳。所以任何一组、任何一个事件都放得进一条空记录，切分总能完成，不对合法的业务载荷另设上限（R3-P2-02）。接收方把同一 `ltx` 的各条记录当作独立事务应用，缺外键的照常暂存等其余几条。`q` 一经提交就不再改变含义。
- 批的 `txs` 是同一条流里 `q` 连续的一段，`from`、`to` 是首尾；批**不可变**（CAS 0），整体明文不超过 `OBJECT_MAX_PLAINTEXT`，组批时逐条加入并按序列化后的大小判断，放不下就开新批。批的外壳（`v`、`k`、`s`、`from`、`to` 与括号逗号）不超过 200 字节，而一条记录不超过 `RECORD_MAX`（比上限少 1 KiB），所以只含一条记录的批一定放得下，组批总能完成。段同理。

### 5.9 段 `<D>/p/<P>/g/<stream>/<q0>-<q1>`

格式同批（`"k": "g"`），覆盖 `[q0, q1]` 且连续，由流的所属机器把若干批合并而成（§6.9）。明文目标 `SEGMENT_TARGET_BYTES`，上限同批。

### 5.10 检查点分区 `<D>/p/<P>/c/<A>`

不可变，地址随机（§2.9），内容由清单里的 `h` 校验。

```json
{
  "v": 1,
  "k": "c",
  "t": "wic",
  "pre": "3",
  "heads": [
    { "id": "01J…", "r": "<rev>", "b": "<rev>|null", "cr": "<rev>", "v": {}, "o": null, "h": null }
  ],
  "acts": [{ "id": "01J…", "m": {} }],
  "rows": [{ "id": "01K…", "r": "<rev>", "a": {} }],
  "conf": [
    {
      "cid": "…",
      "u": "wic|\"01J…\"",
      "lost": "<rev>",
      "won": "<rev>",
      "lv": {},
      "src": "MERGE",
      "at": 1765400000000
    }
  ],
  "vers": [{ "u": "wic|\"01J…\"", "r": "<rev>", "b": "<rev>|null" }],
  "hev": [{ "id": "01K…", "hlc": "…", "e": {} }]
}
```

- 一个分区只装一种东西：`t` 是单元类型（装 `heads` / `acts` / `rows`）或下列伪类型之一：`$conf`（冲突正文，只含 `publishable` 的）、`$vers`（180 天内的版本元数据）、`$hev`（「会话与时间线」的历史事件，不含 `sync_excluded_events` 里的）。
- **记录键**（R1-P1-10）：每条记录有自己唯一的键——`heads`、`acts`、`rows` 用 `unit_key`；`$vers` 用 `unit_key + "#" + rev`；`$conf` 用冲突 ID；`$hev` 用事件 ID。
- **分区划分**：先按 `t` 分；每个 `t` 从 `pre = ""` 开始。分区明文超过 `PARTITION_TARGET_BYTES` 时，按「记录键的 SHA-256 hex」的下一位拆成 16 个子分区（`pre` 加一位），递归。因为记录键各不相同，热点单元的大量历史版本会被分散，拆分一定收敛。`pre` 最长 `PARTITION_MAX_PREFIX` 位；到了最长仍超过目标就保持一个分区，只要求整体不超过 `OBJECT_MAX_PLAINTEXT`；**按单个分区检查**，超过就报 `CHECKPOINT_PARTITION_FULL`、不发布这一代。记录键经 SHA-256 后大致均匀，一个 8 位前缀的分区要装下超过 4 MiB 的记录，需要记录总量大到使平均每个 8 位前缀都接近这个量级，远超实际规模；但这只是分布上的预期，不是保证，所以保留按分区检查的出口（R2-P3-01）。单条记录都很小：大镜像与大事件载荷都已外置（§5.11）。
- 分区明文小于目标的 1/8 且它的 16 个兄弟都存在时，下次换代合并回父分区。
- 冲突、版本元数据、历史事件里早于清单 `T` 的条目在写分区时丢弃（§6.11）。
- 内容：每个单元的头版本（含墓碑）、活动时间的最大值、只增事实全集、可发布的冲突、180 天内版本元数据、历史事件。加载方式见 §6.8「安装检查点」。
- 外置（§5.11）：分区里外置的头版本写 `"v": null, "o": ["<A>"…], "h"`，外置的事实写 `"o": ["<A>"…], "h"`（没有 `a`），外置的历史事件在 `e` 里写 `payload: null` + `po` + `ph`。分区里的 `o` / `po` 一律是 `x/<A>` 的 32 位 hex 地址，不得引用事务记录的 `o/` 块（与 §6.8「不沿用事务记录里的 o/ 块」一致）。

### 5.11 大镜像

镜像的 JCS 文本超过 `LARGE_MIRROR_BYTES` 时外置：把它的 UTF-8 字节按 `CHUNK_RAW_MAX` 切块，每块一个不可变对象，明文 `{"c":"<该块字节的 base64url>","i":<块序号>,"k":"o","v":1}`。base64url 不需要转义，`CHUNK_RAW_MAX` 字节编码后正好 4,194,048 个字符，加上外壳约 30 字节，整体明文不超过 `OBJECT_MAX_PLAINTEXT`（R2-P1-06）。op 与分区里只放块的引用 `"o"`（事务记录里是块序号 `k`，分区里是 `x/<A>` 地址，见本节末）与整份 JCS 文本的 SHA-256 `"h"`，读取方按序拼接字节、校验 `h` 后解析。块明文里的 `i` 是这一块在**它所属的那份镜像或载荷内**的序号，从 0 起，与记录级的 `k` 不同；读取方按 `i` 升序拼接后校验 `h` / `ph`。例：同一记录里镜像 M₁ 两块、镜像 M₂ 一块、事件载荷 E 一块，则 `k` = 0、1 | 2 | 3，`i` = 0、1 | 0 | 0（向量 `sync-protocol/tests/vectors/desk/blocks.json`）。块数 = ⌈字节数 / `CHUNK_RAW_MAX`⌉，没有固定上限（一个 10 MiB 的行约 4 块，`http/src/lib.rs:43`）。

**事件载荷同样外置**（R3-P2-02）：一个事件的 JCS 文本超过 `LARGE_MIRROR_BYTES` 时，把它 `payload` 的 JCS 文本按同样的方式切块，事件里 `payload` 置 `null`，另加 `"po"`（块引用，形式同 `o`）与 `"ph"`（payload JCS 文本的 SHA-256）。接收方拼接、校验 `ph`、解析后照常写入 `events`。事件载荷**没有协议上限**：进度事件带完整证据（`service/src/work/core.rs:577-590`），证据最多 20 条、每条 2,000 个 UTF-16 单位（`domain/src/evidence.rs:67`、`:101-106`、`:123`，`http/src/tools.rs:611-618`），JCS 后的字节数取决于字符：

| 一条 2,000 单位的证据文本 | JCS 字节数（含引号） | 20 条合计 |
| ------------------------- | -------------------- | --------- |
| 2,000 个「汉」            | 6,002                | 120,040   |
| 1,000 个「😀」（代理对）  | 4,002                | 80,040    |
| 2,000 个 U+0001           | 12,002（`\u0001`）   | 240,040   |

（Node 24 `JSON.stringify` 与 `Buffer.byteLength` 实测，字符串转义规则与 JCS 相同。）第三行超过 `LARGE_MIRROR_BYTES`（163,840），必须外置；WI-03 用这三种载荷验收，按 UTF-8 字节数而不是字符数判断。外置后事件只剩 ID、类型名、时间等短列；外壳本身仍超过 `LARGE_MIRROR_BYTES` 时 flush 报 `INTERNAL_ERROR`（`SYNC_EVENT_SHELL`），WI-03 审计全部事件生产路径并为此写断言。

块有两种地址，回收规则不同（§6.9）：

- **事务记录里的块**：`o/<stream>/<q0>-<k>`。记录里的 `o`（op）与 `po`（事件）是**块序号 `k` 的整数数组**，不写地址；`k` 在整条记录内按写入顺序（先 `ops`、后 `ev`）跨镜像与事件载荷连续分配，从 0 起。地址由所属记录的 `(stream, q)` 与 `k` 决定，只由这条流的机器号写。上传批之前先写它的块（CAS 0；已存在且内容相同 = 成功），所以重传是幂等的。
- **发布者为分区新写的块**：`x/<A>`，地址随机，与分区一样按清单的规则管理。分区里的大事件（`$hev`）也用 `x/` 块。

分区换代时，未变化的头版本**按引用沿用**块地址，条件见 §6.8。

### 5.12 B 对象（R6-P2-03）

B = 换钥发起方冻结时的已应用集合（§6.15.2），按项目分别存。

- 存放：新空间里每个项目一组**不可变对象** `<D'>/p/<P>/c/<A>`（地址随机，§2.9），明文 `{"v":1,"k":"B","cov":{ …同 §5.7 cov… }}`；一组里的对象按流 ID 升序切分，每个对象明文不超过 `OBJECT_MAX_PLAINTEXT`。
- 引用：新空间该项目的清单 `rekey = {"from": "<旧 spaceId>", "revoked": 1, "parts": [ {"a": "<A>", "h": "<sha256>", "first": "<流 ID>", "last": "<流 ID>"} ]}`，`parts` 最多 `B_MAX_REFS` 个。
- **上限与预检**：B 的明文总上限 = `B_MAX_REFS × OBJECT_MAX_PLAINTEXT` = 1 GiB。B 的明文大小可以精确算出：每条流 `"<流 ID 21 字符>":{"p":<q>}` 加上例外的十进制数字与逗号；按最坏的 16 位 `q` 计，一条无例外的流不超过 50 字节，所以 1 GiB 能放两千万条流。发起方在冻结事务里先算出 B 的精确明文大小（同一事务、同一份数据），超过上限就回滚、提示 `REKEY_BOUNDARY_TOO_LARGE`，不做任何改动。§10 的 `b_size` 向量给出几组流数与例外数对应的明文字节数。**B 只能完整写出，不截断**；写出后读回校验摘要与条目数，不一致就重写。
- 生命周期：全部保留机器写了 `moved`、或满 `REKEY_OLD_KEEP` 后，任意一次检查点发布把 `rekey` 置空，这些对象随之按「不再被引用的分区」规则删除。
- B 不参与新空间的覆盖判断与回收（ADR §9.5 第 3 步）。

### 5.13 领取文档 `<D>/p/<P>/k/<E>`

可变，单片：`{"v":1,"k":"k","site":1,"inc":"…","session":"<session_id>","op":"<op_id>","hlc":"…"}`。有效性只看中继的 `updated_at`（§6.12）。

### 5.14 换钥标记

- `<D>/revoked`：`{"v":1,"k":"revoked","by":0,"site":1,"at":"…"}`，CAS 0，用旧密钥加密。它只是停止信号，内容不被信任（ADR §9.5 第 2 步）。
- `<D>/moved/<site>`：`{"v":1,"k":"moved","at":"…"}`，CAS 0。

## 6. 算法

伪代码里的 `tx` 都是一个 SQLite 写事务（`store/src/engine.rs:728-756` 的 `run_write`）；没有特别说明时用默认写预算（2 秒，`engine.rs:84`）。

### 6.1 本机写入：标脏、flush、投影、回执（R6-P2-01）

#### 6.1.1 事务内顺序

已订阅项目里的每个服务层写入，事务内的顺序固定为：

```text
① 业务 action 写业务行（含评审提交行等全部行）
② sync::flush(tx)            // 捕获 → 投影 → 进度重算，见 6.1.2
③ 读最终返回视图               // Work::view 等
④ 心跳续租（write.rs:549-551） → sync::flush(tx) 再一次
⑤ 序列化并保存幂等回执（write.rs:552-563）
⑥ 提交（engine.rs:756），commit_hook 兜底
```

- **读返回视图之前必须 flush**：任何把业务行读进返回值的代码，先调 `sync::settle(tx)`（`sync_dirty` 非空就 flush，否则什么都不做）。`Work::view`（`service/src/work/core.rs:813-824`）在函数开头调用；不经过 `Work::view` 的返回路径同样要调，WI-05 逐个改：评审提交（`work/review.rs:733-740`，提交行要挪到读视图之前插入）、检查项（`work/checklist.rs:686-692`）、patch 的 hydrate（`work/patch.rs:391-397`），以及审计时找到的其余位置。
- **守卫**：④ 的第二次 flush 返回「投影或派生进度是否改变了任何本机行」（§6.1.2 的 `changed`）。心跳只续租（`rebind.rs:251-256` 改 `claim_lease_until`），按 §6.5 不改变投影；第二次 flush 报告有变化，说明 action 在读视图之后还写了影响投影的行，**返回 `INTERNAL_ERROR`（`SYNC_FLUSH_ORDER`）并回滚**，不保存一份与提交状态不符的回执。所有构建都开着；未订阅项目 `sync_dirty` 永远为空，不受影响。
- 验收（WI-03、WI-05、WI-08）：每一种写操作，在「会改变投影」的夹具上，首次回执、同 `op_id` 重放、随后读取三者一致。
- `commit_hook` 只兜底「忘了 flush」，不能用来改已经生成的回执。未同步的项目照旧只走 `Work::finish()`（`core.rs:610-614`），不做投影。

#### 6.1.2 flush

flush 在同一个 SQLite 事务里可以被调用多次（③ 之前一次、④ 一次，以及 `settle` 触发的）。**本事务的状态**放在这个连接自己的内存里（与 §3.4 的 `conn_flag` 同处），`commit_hook` 与 `rollback_hook` 清空：

```text
TxState { ltx, hlc, time_source,
          base: Map<(project, unit_key), 头版本快照 | 无>,   // 本事务第一次碰到这个单元时的原始头版本（R1-P2-03）
          ops:  Map<project, Map<unit_key, Op>>,           // 跨多次 flush 累积，同一单元后一次覆盖前一次
          ev:   Map<project, [event]>,
          q0:   Map<project, q> }                          // 本事务在这个项目流里的第一个 q

flush(tx):
  dirty = SELECT DISTINCT project_id, unit_type, unit_id FROM sync_dirty
  if dirty 为空 且 本次没有 touch: return Unchanged
  第一次 flush: ltx = 16 随机字节 hex；hlc = sync::tx_hlc(tx)（§2.3.1，本事务已分配过就是同一个值）
  for (p, u, id) in dirty（$ev 另行收集，§6.1.3）:
    k = unit_key(u, id); row = 本机当前行（事务里的当前值）
    if 第一次碰到 (p, k): base[(p, k)] = sync_heads / sync_acts 里的当前头（可能没有）
    case 合并方式(u):
      L: d = (row 不存在)                        // 只有 rel 会出现
         mirror = 复制列(row); dg = digest(u, id, d, mirror)
         b0 = base[(p, k)]
         if b0 存在 且 b0.digest == dg 且 没被 touch:
             把 sync_heads 恢复成 b0；删掉本事务给 k 写的 sync_versions 行；从 ops[p] 删掉 k；continue
         rev = (hlc, site, dg); cr = b0?.cr ?? (可编号(u) ? rev : null)
         op = {t: u, id, r: rev, b: b0?.rev, cr, v: mirror | d: 1}
         sync_heads[k] = (rev, b0?.rev, cr, mirror)；sync_versions：删本事务给 k 写过的行，再写 (rev, b0?.rev)
      M: op = {t: u, id, m: 非空的复制列}；sync_acts[k] 逐列取最大
      A: op = {t: u, id, r: (hlc, site, dg), a: 复制列(row)}；sync_rows[k] = 这条事实（已存在不变）
    ops[p][k] = op；closure(p, mirror)（§4 引用闭包，补发的 op 放进 ops[p]）；sync_known ← k
  DELETE FROM sync_dirty; conn_flag = false
  for 本次涉及的每个项目 p:
    records = split(ops[p], ev[p])              // §5.8 的拆分规则：组与事件逐个计入，每条记录序列化后 ≤ RECORD_MAX
    if 第一次: q0[p] = 本机在 p 的当前流的下一个 q（流在本次运行里第一次有事务时创建）
    DELETE FROM sync_outbox WHERE ltx = ltx AND project_id = p
    INSERT 每条记录，q = q0[p], q0[p] + 1, …；本机流的 applied_q = 最后一个 q
  changed = project(tx, 受影响的任务)          // §6.5
  return changed                                // 投影写入的值与本机行原值不同，或 computed_progress 变化
```

- **base 固定在事务开始**：同一事务里一个单元被改两次，对外只发最终版本，`b` 是事务开始前的头版本，所以接收方不会去等一个从未发布的中间版本（R1-P2-03）。改了又改回原值，就当没改。
- **q 在事务内确定**：本事务的记录在每次 flush 时整体重算，`q` 从本事务第一个 `q0` 起连续；单写者保证事务进行中没有别的事务在同一条流里分配 `q`。提交后 `(stream, q)` 永不改变含义（换化身重编除外，§6.14.2），所以检查点覆盖、换钥边界 B 都可以把本机自己的事务算进去（R1-P1-06）。
- 「被 touch」：`sync::touch(tx, unit)` 把单元记成本事务必须发出，即使值没变（ADR §2.5：评审 CHANGES_REQUESTED 时原样重写父检查项）。touch 的版本用本事务的 `hlc`，一定比旧头版本新。
- 本机写入后的原始头版本就是本机行的值；投影修正过的值一旦被本机写入，就成为新的原始值（ADR §2.6）。

#### 6.1.3 事件

`events` 表也有生成的触发器（§3.3 `$ev`）。flush 据此把本事务插入的事件按 `seq` 顺序放进 `ev[p]`，载荷解析成 JSON。事件进哪条记录完全按 §5.8 的拆分规则：接在本项目的 op 组后面逐个计入，放不下就另起一条，不要求都在最后一条。单个事件太大时按 §5.11 外置载荷。

#### 6.1.4 补发

「请求补发」（§5.4 `want`）与引用闭包的补发都是把**当前头版本原样**作为 op：`r`、`b`、`cr`、镜像都不变，并带标记 **`"fw": 1`**（转发）。请求补发的那次放进一个新的本机事务（只含补发的 op）。接收方按 rev 去重，对 `fw` 不做区别处理。

`fw` 只在换钥时起作用（R2-P1-07）：转发的 op 不是本机写的内容，即使它所在的记录在本机发件表里、不在 B 里，也**不算自有操作**，不会被带进新空间（§6.15.2）。本机的新写入、本机写入时同时生成的编号单元，都不带 `fw`。

#### 6.1.5 `sync_applying` 的持有（R1-P1-04）

应用、投影、安装检查点、重建都要在 `sync_applying` 下写业务行。规则：**谁插入谁删除**。

```text
applying_guard(tx) -> Guard:
  INSERT OR IGNORE INTO sync_applying VALUES (1)
  owner = (sqlite3_changes() == 1)               // 已经有人持有时，内层拿到的是非持有者
  Guard { owner }，drop 时：if owner: DELETE FROM sync_applying
```

外层（`try_apply`、本机写入里的 `project`、`install`、重建）先拿到持有者的守卫；内层调用拿到非持有者，不会提前删除。已用 SQLite 实测（§10.0）。

### 6.2 应用：接收、暂存、重试

```text
receive(stream, txs):                      // 读到一个批或段
  for tx in txs:
    if covered(本机已加载的清单, stream, tx.q) 或 inbox 已有: continue     // §6.8
    INSERT sync_inbox(state = RECEIVED); 推进 received_q
  apply_ready()

apply_ready():
  repeat until 一轮没有任何事务被应用:
    for tx in sync_inbox where state IN (RECEIVED, STAGED) 且 可以重试, order by (hlc, stream, q):
      try_apply(tx)

try_apply(tx):  一个写事务
  g = applying_guard(tx)
  reason = blocked(tx)
  if reason: 回滚; 标 STAGED(reason, missing); return
  touched = ∪ merge_raw(op) for op in tx.ops          // §6.3，只改 sync_heads / sync_acts / sync_rows / sync_versions 与冲突
  if materialize(touched) 失败（INCOMPLETE）: 回滚; 标 STAGED(INCOMPLETE); return
  for e in tx.ev: INSERT events（id 已有就跳过；seq 取本机项目序号；payload 补 "site"）
  sync::absorb_hlc(tx, tx.hlc)                       // §2.3.1
  project(tx, 受影响的任务)                            // §6.5
  标 APPLIED；推进 applied_q 或写 sync_applied_extra
  drop g; 提交
```

**物化**（R1-P1-04）：先把本事务的全部 op 合并进原始状态，**再**按业务行统一物化，不逐 op 写业务表：

```text
materialize(touched):
  rows = 把被改动的单元映射到业务行：work_items 行 ← 同 id 的 wic、wis、wia；agent_sessions 行 ← ses、sesx；
         review_requests 行 ← 该 REVIEW 任务的生效请求事实 + 它的 rrn；review_submissions 行 ← 该请求的生效提交事实 + rsn；
         knowledge_entries/knowledge_revisions ← kb；其余单表单元一对一
  for row in rows:
    把组成单元的头版本（L）、最大值（M）、事实（A）拼成完整行；不复制的 NOT NULL 列按 §4 的物化规则补
    新建的行缺组成单元（例如有 wic 没有 wis、有 rr 没有 rrn）→ return INCOMPLETE
        （写入方总是把同一行的组合单元放在同一条记录里，§5.8；缺了说明数据不完整，整事务暂存，不写半行）
    生效者变了（rr、rs）→ 重新物化该 REVIEW 任务的整组请求行与提交行（§4）；删除（rel 墓碑）→ DELETE；其余 UPSERT
    rr 事实到达 → 失效集合加入同一 REVIEW 任务的请求与提交；rs 事实到达 → 加入它所属请求的提交
  知识：本机没有这个 slug → 新建条目（ID 优先 origin_id）；追加修订，较新的设为头（§4）
```

`blocked(tx)` 依次检查，第一个命中的就是原因：

| 原因            | 条件                                                                                                                                                      | 什么时候重试                                                         |
| --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `LEVEL`         | `tx.crit` 里有本机不认识的能力                                                                                                                            | 本机升级后                                                           |
| `BASELINE`      | 某个 L op 的 `b` 比本机该单元头版本新（`b > head.rev`，或本机没有头而 `b` 非空），且首次接收不到 `BASELINE_WAIT`                                          | 有新事务应用后；满 `BASELINE_WAIT` 后不再因此暂存                    |
| `FK`            | 事务里**任何一个** op 的镜像（不论是否会胜出）按 §4 有数据库外键的引用指向的单元，在原始状态层（`sync_heads` 未删除 / `sync_rows`）里没有，本事务里也没有 | 有新事务应用后                                                       |
| `NUMBER`        | 物化后某个业务行的 `local_no` 会与本机另一条（ID 不同、同类编号）相同                                                                                     | 本机任何可编号行的 `local_no` 变化后                                 |
| `INCOMPLETE`    | 物化时新建的行缺组成单元（上文）                                                                                                                          | 有新事务应用后                                                       |
| `MISSING_BLOCK` | §6.10 `route`：有外置项读不到，且不被本机当前原始状态拥有                                                                                                 | `waiting` 里每一项的解除条件全部满足（§6.10 表）；每天对水位时也重试 |

- 外键检查对全部 op 做、不看是否胜出：外键目标一旦存在就不会消失（同步中的项目只有关系边与搁置会被硬删，它们不被任何行引用），所以「哪些事务最终能应用」与到达顺序无关（§8.3）。
- 其余唯一约束按 §4「唯一约束审计」在物化里处理，不会在 SQLite 层报错。
- 暂存的事务不挡同一流后面的事务；这条流的 `applied_q` 停在它前面，后面已应用的进 `sync_applied_extra`。
- **提示**：`FK` 暂存超过 1 小时：设置页「等待中的数据」列出它，并主动重读一次全部流；超过 7 天，设置页提示一次。人工出口按 ADR §2.3，**没有**「忽略并继续」。
- **异常时间提示**：应用的事务 `hlc` 物理部分比本机时钟与当前中继时间都超前 `CLOCK_ANOMALY` 以上，照常应用并吸收，设置页与 brief 加一行 `notice`（ADR §1.2）。

### 6.3 合并到原始状态

```text
merge_raw(op) -> 被改动的单元:
  u = op.t; k = unit_key(u, op.id)
  case 合并方式(u):
    L: h = sync_heads[k]
       sync_versions ← (op.r, op.b, now)（已有就跳过）
       if h 不存在 或 op.r > h.rev: newer_arrived(op, h); sync_heads[k] = op; return {k}
       if op.r < h.rev: older_arrived(op, h); return ∅
       return ∅                                         // 同一版本
    M: sync_acts[k] 逐列取最大；有列变大就 return {k}
    A: if sync_rows 没有 k: 插入 (k, op.r, op.a); return {k}
       return ∅
  sync_known ← k
```

- **相同 rev 不同内容**：只可能是 SHA-256 碰撞，保留先到的，记一条完整性日志（ADR §1.2）。
- M 与 A 的合并与顺序无关，不产生冲突。

### 6.4 冲突判定、保存与确认

尽力而为（不承诺 2）。到达方向由调用处明确给出，不从参数大小推断（R1-P2-02）：

```text
newer_arrived(x, h):        // x 刚到，比头版本 h 新，x 成为头
  if h 存在 且 x.b ≠ h.rev 且 镜像(x) ≠ 镜像(h): record(lost = h, won = x)
older_arrived(x, h):        // x 刚到，比头版本 h 旧
  if 镜像(x) ≠ 镜像(h) 且 不存在 v ∈ sync_versions(k) 使 v.base == x.r: record(lost = x, won = h)
record(lost, won):
  id = hex(SHA-256(JCS([unit_key, lost.rev])))
  INSERT OR IGNORE sync_conflicts(id, …, lost 镜像, source = 'MERGE', publishable = 1, detected_at, lost_hlc_ms)
```

- 冲突 ID 只由单元与被覆盖版本决定，各机器对同一事实得出同一 ID。
- **保留**：`sync_conflicts`、`sync_versions` 按 `CONFLICT_KEEP`、`VERSION_META_KEEP` 清理；检查点只带 `publishable = 1`、`T` 之后、180 天内的（§6.8、§6.11）。`REJOIN`、`REKEY`、`QUARANTINE` 来源的只在本机（R1-P1-11）。
- **确认**：USER「知道了」写一条 `ack` 事实。brief 列本项目 `BRIEF_CONFLICT_DAYS` 内、没有 `ack` 的冲突，按单元去重、按发现时间倒序，最多 3 行，其余写「另有 N 条」；与投影修正（§6.5）共用这 3 行。
- **恢复这一版**：USER 把 `lost_json` 作为一次新的本机写入，因果保证它胜出。

### 6.5 业务投影（四步，R5-P1-01）

输入只有原始状态（`sync_heads`、`sync_acts`、`sync_rows`），不读别的任务的投影结果。

**受影响的任务**（ADR §2.6 触发表，加上进度依赖，R1-P1-08）：本次合并、安装或本机写入中：

| 变化                                   | 投影（第 ③ 步）重算                                                               | 进度（第 ④ 步）重算                                                                    |
| -------------------------------------- | --------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| `wis` T                                | T                                                                                 | T 及其有效祖先                                                                         |
| `ck` K                                 | K.work_item_id                                                                    | 同左及其有效祖先                                                                       |
| `blk` B                                | B.work_item_id（非空时）                                                          | 同左及其有效祖先                                                                       |
| `ses` S 的 `closed_at`                 | 原始头里 `claimed_by_session_id = S` 的全部任务                                   | 同左及其有效祖先                                                                       |
| 新的 `rr`、`rs` 事实                   | 所属请求事实的 `parent_checklist_id` 所属的任务，**不论附带的 `ck` 版本是否胜出** | 同左及其有效祖先                                                                       |
| `wic` T（`parent_id`、`weight`、新建） | —（投影不读内容组）                                                               | **变化前后**两条有效祖先链；有效父子树的断环结果因此改变时，整个受影响连通块的全部任务 |

```text
project(tx, tasks):
  g = applying_guard(tx)
  // ① 最新裁决与「批准针对旧版本」
  for 受影响任务的每个检查项 K:
     eff = argmax_r { rs 事实 | rr 事实(rs.request_id).parent_checklist_id = K }      // 全部事实，不论是否生效（§4）
     stale(K) = eff 存在 且 eff.verdict = 'APPROVED' 且 rr(eff).parent_checklist_digest ≠ ck_digest(K 的头版本)
  // ② 有效检查项（复用 gate.rs 的 W-091、W-092 谓词：domain/src/gate.rs:133-155）
  ok(K) = (K.status = SKIPPED 或 (K.status = DONE 且 (不要求证据 或 证据数 > 0))) 且 ¬stale(K)
  // ③ 任务投影
  for T in 投影集合:
     raw = wis 头(T); out = raw
     if raw.status = DONE 且 (∃ K ∈ T: ¬ok(K) 或 ∃ ACTIVE blocker(T)):            // W-094：gate.rs:169-177
        out.status = out.phase = VERIFYING; out.completed_at = null
        out.claimed_by_session_id = null; out.claim_lease_until = null           // assignee 保留（core.rs:196）
        标 MERGED_INCOMPLETE（附原因）
     elif raw.status ∈ {DONE, CANCELLED} 且 raw.claimed_by_session_id 非空:
        out 清领取                                                                // C-03
     elif raw.claimed_by_session_id = S 且 ses(S) 存在 且 ses(S).closed_at 非空:
        if raw.status = CLAIMED: out.status = out.phase = READY; out.assignee_agent_id = null
        out 清领取                                                                // session.rs:1593-1601
     写本机行的状态组 = out
  // ④ 进度：沿有效父子树重算进度集合（未完成父任务读子项投影后的进度，core.rs:677-710；
  //    DONE 固定 100，progress.rs:44；VERIFYING 上限 99，progress.rs:36）
  recompute(进度集合)
  drop g
  return 本机行（状态组、computed_progress）是否有变化
```

- `ses(S)` 不存在时按「会话未知」：不释放。
- 带 `MERGED_INCOMPLETE` 的任务不进 `next`、`stale`，只进 brief `notice`。原始头仍是 DONE 时，条件补齐后下一次投影自动回到 DONE。
- 每一步只读原始状态与前几步的结果，与计算顺序、到达顺序无关。验收（WI-05）：随机到达顺序下的增量结果，与「全量重建原始状态后整体投影、整体重算进度」逐行相同（§8 P5）。

### 6.6 有效图

- **有效父子树**：每个任务至多一个父（`wic.parent_id`）。在原始父指针图里找环（每个连通块至多一个环）；每个环里 `wic` rev 最大的任务视为无父。有效深度不限，`recompute_all`（`core.rs:631-655`）改为沿有效树、带已访问集合。本机新写入的成环与深度校验（`service/src/work/graph.rs`）基于有效树。
- **有效依赖图**：现存的 `BLOCKS` 边按 `(rev, source_id, target_id)` 升序逐条加入，会成环的跳过。
- 被跳过的父指针与依赖边在相关任务上标「结构冲突」，进 brief `notice`。

### 6.7 编号

#### 6.7.1 分配与前置条件

- 发布或订阅前检查该项目七类编号的 `local_no` 都 `< NO_SEGMENT`，否则不能同步（`SYNC_PROJECT_NOT_ELIGIBLE`）。
- 本机新建可编号条目：`site == home` 用原计数器，否则用 `<名>@s<site>`，`local_no = (site + 1) × NO_SEGMENT + n`。`n` 超过 `NO_MAX_IN_SEGMENT`：`VALIDATION_ERROR`，`details.reason: "NUMBER_RANGE_EXHAUSTED"`。
- **推计数器**：每次读到清单，把本机各计数器推到 `max(本机, cm.maxNo[本机 site][名] + 1)`；收到合并来源的 `ali` 时，原机器把原计数器推到「合并前用过的最大号 + 1」（ADR §5.2 第 4 步）。

#### 6.7.2 相撞与改号（ADR §9）

```text
相撞: 两个不同 ID 的可编号条目（同一计数器），物化后的 local_no 相同（rr、rs 只看生效的那条，§4）
保留: cr 较小的那条（cr 含摘要与机器号，不会相同）
改号方: owner = 这个编号所在段的机器号（local_no < NO_SEGMENT 时是 home）
owner 上任何一个进程发现本段相撞:
   m = 较大那条的编号单元最新镜像（wic、obj、ms、blk、rec 是该单元本身；rr、rs 是 rrn、rsn），
       可以取自 sync_heads，也可以取自暂存事务里该单元 rev 最大的 op
   m.local_no = 本段下一个号
   作为一个独立事务写出: op = {t, id, r: 新 rev, b: m 的 rev, cr: 不变, v: m}
   同事务写 ali 事实: old_key = 改号前的规范编号，entity = 较大那条的 ID，src = RENUMBER
接手（owner 已撤销或长期不出现，USER）: 同上，新号取本机的编号段
```

- 改号事务自带编号单元的完整镜像，任何机器都能独立落库；之后重试暂存事务时，该单元按取较新只会落改号后的镜像，不会再用旧编号插入。`rr`、`rs` 的改号只写 `rrn`、`rsn`，事实的 `r` 不变，裁决先后不受影响（R1-P1-02）。
- 两台机器同时接手：两次改号是同一单元的两个版本，取较新；败方分配掉的号空着不再用。
- 改号产生的旧编号与合并产生的一样进入歧义集合 `AK`（§2.11）：照抄旧编号写入一律 `KEY_AMBIGUOUS`，保留方由 §2.11 的写法保证始终有可直接写的编号（R1-P1-01）。

#### 6.7.3 解析

`ProjectKeys::parse_key(class, input)`（代码里的名字；本文早先写作 `ProjectKeys::parse(input, 项目上下文)`，是同一个函数；记录另有 `parse_record`，两种字母一起试），输入先 trim、转大写（`domain/src/keys.rs:15-17`）。从未同步的项目（`home_site` 为空）只走原来的解析器，下面的扩展分支都不进（§2.11「适用范围」）：

```text
c = canon(输入)                                    // §2.11：先解析再规范化，所有分支共用
CODE~<ULID>:          按 ID 找（类由参数决定）
X~S:                  候选 = 持有 c 对应 local_no 的条目 ∪ ali 里 old_key = c 的实体；按 ID 后缀 S 选
带 S<home> 的写法:     local_no = n，不歧义
c ∈ AK:               写入 → KEY_AMBIGUOUS(reason RENUMBERED)；读取 → 当前持有者 + notice
否则:                 local_no 按 §2.10 由 (s, n) 算出
项目代码歧义（ADR §4）: 同时有项目 X 与 X-S<数字> → KEY_AMBIGUOUS(reason PROJECT_CODE)
```

`candidates[]` 每项 `{key, site, siteName, title, version}`，`key` 是 §6.7.4 给出的可直接写的编号；`fix` 给出按第一个候选重试的完整调用；原请求带 `expected_version` 的换成候选的当前版本。

#### 6.7.4 输出（N10 = B）

`ProjectKeys` 持有项目代码、`home_site`、歧义集合 `AK` 与每个歧义编号的候选：

```text
format(条目):
  k = canon(条目)（§2.11）
  if k ∉ AK: return k
  if s == home: return CODE-S<home>-<类>-<n>
  L = 能区分 k 的全部候选的最小后缀长度（从 SUFFIX_MIN 起）
  if L ≤ SUFFIX_MAX: return k + "~" + ID 末尾 L 位
  return CODE + "~" + 完整 ID                       // 后缀出口，必然唯一
```

**结构化编号一律按条目 ID 现算**，不读存下来的字符串；历史正文、事件 payload 文字、幂等重放的原回执不改写（ADR §5.3 通道清单，WI-01/08/13）。

### 6.8 检查点：覆盖判断、安装与发布

**覆盖判断**（统一一处实现，ADR §7.3）：

```text
covered(cm, s, q) = s ∈ cm.cov 且 (q ≤ cm.cov[s].p 或 q ∈ cm.cov[s].x)
```

不在 `cov` 里的流（从未见过的、已退休的）一律未覆盖，从 `q = 1` 读。

**安装检查点**（R1-P1-07、R2-P1-04、R3-P1-01）。每个项目在 `sync_projects` 里记一个**基础证明** `(installed_space, basis_gen)`：本机原始状态已经包含空间 `installed_space` 第 `basis_gen` 代清单的全部效果。读到清单 `cm` 后，满足下面任一条件就必须整代安装：

1. `installed_space` 不等于当前空间 ID（首次订阅；换钥后的新空间第一代 `cov` 是空的，但 `parts` 不空，不能凭覆盖集合跳过）；
2. `cm.rg > basis_gen`：本机的基础之后有流退休过。退休流的效果只留在快照里，它的日志已回收、`cov` 里也没有它，凭覆盖集合看不出本机缺它（R3-P1-01）；
3. 本机已应用集合不包含 `cm.cov`（落后太久，日志已回收，只能从检查点追赶）。

三条都不成立时不安装，在一个写事务里把 `basis_gen`、`cm_gen`、`cm_revision` 设成这一代的值。理由：第 `g` 代快照的效果 = `cov(g)` 覆盖的事务 ∪ 第 `g` 代之前退休的流的事务（退休前它们已被覆盖，效果进了快照）。条件 2 不成立，说明 `(basis_gen, g]` 之间没有退休，`g` 之前退休的流都在 `basis_gen` 或更早退休，它们的效果按基础证明已在本机；条件 3 不成立，说明 `cov(g)` 覆盖的事务都已应用。所以本机拥有第 `g` 代的全部效果。

`rg`（§5.7）是这个空间里最近一次从 `cov` 删掉流的那一代：发布时删掉了 `base.cov` 里的任何流，`rg = 新 gen`，否则沿用 `base.rg`。基础证明在下列事务里写入，都是同一个事务里与状态一起提交：安装（`basis_gen = cm.gen`）、上面的「不安装」判断（`= cm.gen`）、自己发布成功（`= 新 gen`，快照就是本机状态）、换钥重建（§6.15.2，`=` 重建所用清单的 `gen`）、换钥发起方切换（§6.15.1，`= 1`）。清单还不存在时视为 `{gen: 0, rg: 0, cov: {}, parts: []}`，对它「安装」只写 `(当前空间, 0)`。清单的 `gen` 小于本机 `basis_gen` 是中继回滚，按 §6.16 处理，不做安装判断。§10.6 有对应向量。

```text
install(cm):
  准备（事务外，可以很久）:
    读 cm.parts 的全部分区与它们引用的大镜像块，逐个校验 h；任何对象 404 或校验失败 → 放弃，重读清单再来
  安装（一个写事务，store.submit_with(INSTALL_BUDGET)，engine.rs:523-542）:
    g = applying_guard(tx)
    for 分区里的每条记录: merge_raw（§6.3，冲突判定同样按到达方向）
    $conf → sync_conflicts（INSERT OR IGNORE，publishable = 1）；$vers → sync_versions；$hev → sync_history_events
    sync::absorb_hlc(tx, 分区里全部 rev 与 $hev 的 hlc 最大值)        // §2.3.1；因果：装过的版本之后的本机写入一定更新
    materialize(全部被改动的单元)；project(全部受影响任务)；进度沿有效树全量重算
    已应用集合 ∪= cm.cov（applied_q 取较大，例外并入，前缀追上的例外删掉）
    inbox 里被 cm.cov 覆盖的事务标 APPLIED（它们的效果已在检查点里）
    sync_projects.cm_gen、cm_revision、history_floor_ms = cm 的值；(installed_space, basis_gen) = (当前空间 ID, cm.gen)
    drop g; 提交
  超出预算: 整体回滚，本机什么都没改；回滚阈值翻倍重试（最多 10 分钟），仍不够 → 状态 SYNC_INSTALL_TOO_LARGE
  （预算是回滚阈值，不是持锁时长的硬上限，见 §6.15.2 末尾）
```

不允许分批安装：分批会留下「水位已覆盖、状态没装完」。

**发布**：

```text
publish(p):
  触发: 某流未覆盖日志明文 > CHECKPOINT_LOG_BYTES，或距 cm.at 满 CHECKPOINT_EVERY，或清单超过 MUTABLE_SOFT_PLAINTEXT，
        或本机有可退休的旧流（§6.9）
  base = 读 cm（记下中继修订号 R）；先对 base 做安装判断（必要时安装），之后才写任何对象
  A = 本机已应用集合（含本机自己的流，§6.1.2）
  可以发布 ⇔ (installed_space, basis_gen) = (当前空间, base.gen) 且 A ⊇ base.cov（superset，§8.5）
  ret  = { s ∈ base.cov : retirable(s) }（§6.9）
  drop = { s ∈ A − base.cov : s 不是本进程当前的流，且 b/<s>/、g/<s>/ 没有任何文档 }
  新 cov = A − ret − drop；新 rg = (ret 非空 ? base.gen + 1 : base.rg)
  对每个 (t, pre):
    heads / acts / rows: 由本机原始状态里属于 base.policy 范围的条目算出
    $conf / $vers / $hev: base 对应分区的内容 ∪ 本机的（$conf 只取 publishable；$hev 去掉 sync_excluded_events），
                          去掉 180 天以前的与早于 base.T 的
    明文与 base 里同一 (t, pre) 分区的 h 相同 → 按引用沿用（复制 a、h、o）
    否则写新对象：新地址（§2.9），CAS 0。分区里外置的头版本与事件（§5.11），块地址只能沿用 base 的 parts[*].o 里出现的；
                         其余一律写新的 x/ 块。**不沿用事务记录里的 o/ 块**（R3-P2-01）
  新清单 = {gen: base.gen + 1, rg, cov: 新 cov, parts, policy: base.policy, T: base.T,
           maxNo: max(base.maxNo, 本机), rekey: base.rekey, by, at}
  PUT cm expected_revision = R；409 → 从头再来（重新读 base，新对象重新写；这次写的成为孤儿，§6.9 回收）
  成功 → 一个写事务：basis_gen = 新 gen，cm_gen、cm_revision 跟着更新
```

- 改范围（§6.13）与推进 `T`（§6.11）也是对清单的 CAS，规则相同：除了被改的那一项，其余字段由同一个 `base` 得出。
- **`drop` 为什么不推进 `rg`**（R4-P1-01 修正了 r4 的推理）：本机流水位不删，所以 `A` 里常有早已退休的流，每次都把它们加回 `cov` 再退休，会逼所有机器反复重装。略去它们是安全的，理由按来源分两种，**不依赖**「看不到日志 = 曾被覆盖」：
  - 别的机器的流：本机应用过它的事务，说明这些事务**确实上传成功过**（或者本机是安装时从某一代 `cov` 得到它的）。现在一个文档都没有，只能是所属机器按 §6.9 回收了日志，而回收要求 `q ≤ cm.cov[s].p`；所以它曾在某一代 `cov` 里，又不在 `base.cov` 里，只能是被 `ret` 删掉的，那一次已推进 `rg`。
  - 本机以前的流：上传成功过的事务同上；没上传成功的事务，在换化身时已全部重编进本机当前的流（§6.14.2），内容随当前流发出。在途的旧请求以后才落地，这条流就重新有了文档，下一次发布不再 `drop` 它。
  - `drop` 只是「这一代不声明覆盖」，不删除任何数据；判断错了的代价是读取方从 `q = 1` 重读这条流，重放按 rev 与事件 ID 去重。
- 只有从 `base.cov` 里删流（`ret` 非空）才推进 `rg`。`b/`、`g/` 每次发布只列一次。
- 只能按引用沿用**作为基础的那一代**清单里出现的对象；新内容一律在读到这个基础**之后**写到新地址。这是 §6.9 回收安全性的前提。发布没有时限：一次发布拖得再久，也只会在 CAS 时因为修订号变了而失败，不会引用一个已被删除的对象（R3-P1-02）。

### 6.9 批合并、回收与流退休

- **批合并成段**：流的所属机器每 `SEGMENT_EVERY`，把自己已上传的连续批合并成段（先写段，CAS 0），再删掉这些批。只动自己的。
- **回收日志**：所属机器删除自己流 `s` 的批或段 `[q0, q1]`，当且仅当 `q1 ≤ cm.cov[s].p`，并且（所有未撤销机器设备文档里的 `applied[s] ≥ q1`，或者当前清单已生效 `GC_GRACE`）。只看前缀，不看例外。
- **流退休**（ADR §9，R4-P1-01）：ADR 的前提是「它的全部事务都被当前检查点覆盖」。「化身已结束、列不到日志」证明不了这一点：结束前发出的批可能还在路上，晚于重启与回收才在中继生效（中继的 CAS 0 不看名册与清单，`apps/relay/src/handlers.ts:69-94`、`documents.ts:299-323`）。能证明「全部」的只有这条流的所属机器：它知道自己在这条流里分配过的最大 `q`。所以：

  ```text
  retirable(s) ⇔  只由 s 的机器号上的进程判断（别的机器的流一律不退休）
                  ∧ s 是本机以前某次运行的化身，不是本进程的
                  ∧ F = 本机 sync_streams 里 s 的 applied_q（本机在 s 里分配过的最大 q：本机写入在 flush 时即计入，
                        换化身重编不减少它，§6.14.2）
                  ∧ s ∈ base.cov ∧ base.cov[s].x 为空 ∧ base.cov[s].p ≥ F
                  ∧ 列 b/<s>/、g/<s>/ 没有任何文档（含分片，§6.9 末尾）
  ```

  `base.cov[s].p ≥ F` 说明 `s` 里的每一个事务（包括结束前发出、还在路上的）都已被某一代清单覆盖、效果都在快照里；以后再落地的旧批只会是已覆盖的内容，读取时按已应用处理（§6.10）。满足时下一次发布清单删掉 `cov[s]` 并推进 `rg`。本机 `sync_streams` 不删（B 取自本机，§6.15）。
  - **代价**（R5-P2-01）：一台机器在退休自己的旧流之前长期停机（或被撤销后不再运行），它**所有**尚未退休的流都留在 `cov` 里，不只最后一条；数量没有协议上界，按实际遗留流数计（无例外的一项约 30～50 字节）。它们与其他内容一起受清单大小约束：超过 `MUTABLE_SOFT_PLAINTEXT` 时设置页提示（指出是哪台机器的流），超过 `MUTABLE_MAX_PLAINTEXT` 时按 `CHECKPOINT_MANIFEST_FULL` 拒绝发布这一代（安全失败：本机写入、日志上传与应用照常，只是不再换代、日志不再回收）。恢复路径是那台机器回来运行一次（它会退休自己的旧流），或者换钥（§6.15：新空间的 `cov` 从空开始）。这比 ADR 的「任何发布者都可以删」更保守，删除安全性没有放宽，代价是上述容量风险。
  - **克隆**（§6.14.3）时 `F` 不是完整上界：原进程在被识别之前可能又写了 `q > F` 的事务，`p ≥ F` 证明不了它们。这条路径的安全性不靠 `p ≥ F`，而靠两点：① 没被覆盖的记录，它的块谁都不删（下表，`q ≤ ever_p` 才删）；② 退休流上迟到落地的记录照常读取与应用（§6.10），下一次发布按 `drop` 的规则（这条流又有文档了）把它加回 `cov`。所以退休可能提早，但不丢数据。

- **覆盖记忆**：每次读到清单（安装判断、安装、发布），在同一个写事务里对 `cm.cov` 的每条流更新 `sync_streams.ever_p = max(ever_p, cov[s].p)`。`q ≤ ever_p` 说明 `(s, q)` 曾被一份被接受的清单覆盖：覆盖只增，退休又要求全部覆盖，所以它的效果在之后每一代快照里。
- **发件表保留**：本机自有事务在 `covered_at` 之后满 30 天（清单已生效 30 天）才从 `sync_outbox` 删除（ADR §7.3）。

**回收分区、B 对象与大镜像块（R1-P1-09）**。安全性来自两条不变量：

1. 对象地址每次写入都是新的随机值（§2.9），所以「新写入」永远不会指向一个已有对象；
2. 一代清单只能引用「它的基础清单引用过的对象」或「读到这个基础之后新写的对象」（§6.8），而清单 CAS 保证每一代的基础就是上一代；`o/` 块从不被新引用，只能从基础继承。

由此：**一个对象一旦不被当前清单引用，以后从当前清单派生的任何一代都不会再引用它**。剩下的风险只有一种：一个还没提交的发布，基础是更早的一代，却新写了这个对象。孤儿回收用**清单屏障**排除它，不依赖任何时钟（R3-P1-02）：

```text
collect_orphans(p):                                    // 任何已追平的机器
  L = 列 c/、x/，只取中继 updated_at 早于「当前中继时间 − ORPHAN_GRACE」的对象   // 效率过滤，不承担安全性
  (cm1, R1) = 读清单
  C = L − cm1 引用的对象（parts[*].a、parts[*].o、rekey.parts[*].a）
  if C 为空: return
  PUT cm 明文与 cm1 逐字节相同，expected_revision = R1   // 屏障：中继无条件把修订号加 1（documents.ts:324-336）
  409 → 放弃这一轮，下次再来
  删除 C 里的对象（404 视为已删）
```

- **分片**：回收按**逻辑对象**判断。列表返回的是物理文档，`<逻辑键>.<d>.<i>`（§5.1）是逻辑键的附属分片：逻辑对象被引用，它的分片一律算被引用；删除逻辑对象时连同它的分片一起删（先删第 0 片，再删分片）；第 0 片不存在的分片属于一次尚未提交的写入，计入「这个逻辑键有文档」（例如 `b/<s>/` 下只有分片也算有文档），由 WI-06（信封）与 WI-07（回收）实现并验收。

为什么安全：`C` 里的对象在列出时已经存在，所以写它的发布者在屏障提交之前就读了自己的基础，基础修订号 ≤ `R1`。屏障提交后清单修订号是 `R1 + 1`，这些发布者的 CAS 期望值都不等于它，必然 409（`documents.ts:324` 严格相等）；如果其中一个先于屏障提交，屏障自己 409、这一轮什么都不删。屏障之后的每一代都从 `R1 + 1`（内容同 `cm1`，不引用 `C`）派生，按不变量 2 不会引用 `C`。`ORPHAN_GRACE` 只是让回收者不去打断刚开始的发布：时钟估错了，代价是一次发布 409 重来，不会删错对象。屏障会让正在读清单的机器看到修订号变化而从头重读（§6.10），所以每个项目每轮最多一次，只在 `C` 非空时发生。

回收规则：

| 对象                                       | 谁可以删         | 条件                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ------------------------------------------ | ---------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 被自己这次 CAS 换掉的分区、B 对象、`x/` 块 | 发布者           | CAS 成功后满 `GC_GRACE`（只为让正在读旧一代的机器读完；它们读到 404 会从头再来）                                                                                                                                                                                                                                                                                                                                                                                              |
| 孤儿分区、B 对象、`x/` 块                  | 任何已追平的机器 | 按上面的 `collect_orphans`：不被屏障所基于的清单引用，且屏障 CAS 成功（R3-P1-02）                                                                                                                                                                                                                                                                                                                                                                                             |
| `o/<stream>/<q>-<k>` 块                    | 任何已追平的机器 | **`q ≤ 本机 ever_p[stream]`**（这条记录曾被覆盖，见上文「覆盖记忆」），且这条记录所在的批或段现在不存在（R4-P1-01）。不看名册、不看流是否退休、不看当前 `cov`。理由：清单从不引用 `o/` 块（§6.8 只沿用 base 的 `o`，归纳下去没有一代引用过它），所以它只被自己那条记录所在的批或段引用；记录已被覆盖，它的效果在快照里，以后即使有在途的旧批落地、引用到已删的块，读取方也按已应用处理（§6.10），不需要它。**从未被覆盖的记录，它的块谁都不删**：在途的批随时可能落地并需要它 |

### 6.10 上传与读取

- **上传**：写入去抖 `UPLOAD_DEBOUNCE` 后，把每个项目 `PENDING` 的发件记录按 `q` 组成批（§5.8，记录边界在 flush 时已定，上传不再拆分），先写记录引用的 `o/` 块（地址固定，重写幂等），再 CAS 0 写批。成功或「409 且解密后逐字节相同」→ `UPLOADED`。409 且内容不同：这条流已被别的进程写过（只可能是克隆后同一 `inc`）→ 本进程换新 `inc`、把 `PENDING` 记录重编进新流（§6.14.2），并按 §6.14.3 检查克隆。
- **读取**：首次订阅或游标过期：读清单 → 需要时安装（§6.8）→ 列 `b/`、`g/`，读每条流未覆盖的部分 → 应用。读分区 404、或清单修订号在读取期间变了 → 从读清单重新开始（ADR §7.4）。列出的批 404 或某流出现 `q` 缺口 → 重读清单一次；同一修订号下仍然如此，读得到的事务照常收进 inbox（不连续的应用后进 `sync_applied_extra`，§6.2），这条流不再触发重来（退休流上迟到落地的旧批就是这种情况）。
- **外置块读不到**（R4-P1-01 至 R7-P2-02）：读到或重试一条记录 `(s, q)` 时，只用下面**一个函数**决定它的去向；同一批里的其他记录各自独立调用，互不影响。

  **前提**（函数依赖、本文其余部分保证的事实）：
  - F1：404 不提供任何信息。中继删除不留痕迹，丢数据与合法回收的响应相同（`documents.ts:369-386`、`handlers.ts:191`）。
  - F2：本机已应用集合只有两种增长方式：`try_apply` 成功（§6.2），或者被一份本机已接受的清单覆盖（`receive` 的跳过、安装检查点）。函数不引入第三种。
  - F3：「本机拥有某项」只看**当前原始状态**：L 看 `sync_heads` 里同一单元的头，A 看 `sync_rows`，事件看三张事件表。`sync_versions`、`$vers` 只是元数据，不含镜像，**不算拥有**（R7-P1-01）。事件另有一种「不需要」：已按 N4 合法省略（过了保留期）。它是剔除的依据，不表示事件在本机（R8-P2-01）。
  - F4：输入边界（R8-P3-01）：进入 `route` 的每一项只有两种状态——内容有效（解密、格式、`h`/`ph` 校验都通过），或确定的逻辑块缺失（404）。分片不完整（`OBJECT_INCOMPLETE`）、摘要不符、解密失败、格式错误、网络与其他读取错误由外层读取路径处理（§5.1，`sync-protocol/src/envelope.rs:177-203` 已区分这几类）：本次不应用、不推进已应用集合、不进入 `route`，按读取失败稍后重读。

  ```text
  route(rec = (s, q)) -> SKIP_COVERED | APPLY(items) | STAGED(MISSING_BLOCK, waiting)
    if covered(本机清单, s, q) ∨ q ≤ ever_p[s] ∨ (s, q) ∈ 已应用集合:
        return SKIP_COVERED                       // 与 receive 对已覆盖事务完全相同（F2 的第二种）
    对 rec 的每一项（每个 op、每个事件）定状态:
        可读   = 内联，或外置且全部块读到、h 校验通过
        缺失   = 外置且有块 404（第一次遇到 404 时先重读清单、做安装判断，再重新走 route；这只是刷新）
    对每个缺失项判断 owned:
        L     : sync_heads 里有这个单元的头（含墓碑），且 head.rev ≥ op.r
        A     : sync_rows 里有这个单元键
        事件  : 事件 ID 在 events、sync_history_events 或 sync_excluded_events 里；
                或内联外壳的 created_at 早于 max(cm.T, 现在 − 180 天)（N4 已允许清理）
        （M 不外置，不会缺失）
    waiting = 不 owned 的缺失项
    if waiting 非空: return STAGED(MISSING_BLOCK, waiting)   // 整条不应用
    return APPLY(rec 去掉 owned 的缺失项)                  // 全部可读项：内联项与读到的外置项，一个不少
  ```

  `APPLY` 交给 `try_apply`（§6.2），外键、`INCOMPLETE`、编号照常判断，可能照常暂存；成功才计入已应用集合。被剔除的 owned 项合并时本来就是空操作（L 头已不比它旧，A 事实不可变且已在，事件已在或已按 N4 清理），不再为它们生成冲突记录与版本元数据，与检查点追赶缺中间版本相同（ADR §7「落后的机器」）；剔除了按 N4 清理的事件时，本机时间线记一条「同步：部分原事件已不可取回」（每条流至多一条）。

  **保证**（对应 §8.6 P12）：
  - 不虚增（无条件）：`APPLY` 分支计入已应用集合的记录，逐项满足：L 由同一单元的当前头支配（`head.rev ≥ op.r`）；A 事实在 `sync_rows`；M 由本机当前值逐列支配；事件在三张事件表之一，**或**满足 N4 的历史省略规则（`created_at` 早于 `max(T, 现在 − 180 天)`，此时事件不在本机是允许的）（R8-P2-01）。`SKIP_COVERED` 分支的含义就是「被覆盖」：效果由检查点按它的范围策略与历史规则承担，范围外的正文、`$hev` 之外的事件本来就不保证在本机，这是 ADR 既有语义。
  - 解除（有条件，R8-P2-02）：`STAGED(MISSING_BLOCK)` 在下列任一事件后重新调用 `route`，每天对水位时也调用一次。`waiting` 里**每一项**都满足自己的解除条件（或出现独立覆盖证明）之后，**下一次重试**才离开 `MISSING_BLOCK`；条件成立与离开暂存不是同一时刻，前提是接收方持续运行、时间推进、重试按上面的触发公平执行：

    | 缺失项 | 解除条件                                                                                                                                 | 是否一定发生                                                                                                                                                                                     |
    | ------ | ---------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
    | 事件   | 块重新出现；事件进入三张表之一；`created_at` 落到 `max(T, 现在 − 180 天)` 之前                                                           | 条件一定成立：最迟在保留期结束时；离开暂存发生在之后的下一次重试                                                                                                                                 |
    | L、A   | 块重新出现（所属机器按 §6.16 补传）；该单元的头 `≥ op.r` 或该事实经别的事务、检查点安装、范围重开回填（§6.13 用原 rev 重新发布）进入本机 | **不一定**：中继丢了块且所属机器不再上线、或该单元所在范围一直关闭且持有正文的机器不上线时，会一直等待。这是范围关闭（用户选择不同步这部分正文）与 §6.16「不承诺 6」的既有后果，不是新的数据丢失 |

    离开 `MISSING_BLOCK` 只表示进入 `try_apply`，之后仍可能因 `FK`、`NUMBER`、`INCOMPLETE` 暂存（§6.2），两件事分别验收。

  - 设置页按 `waiting` 的原因分别提示：「等待中继补传」「等待其他机器回填（范围曾关闭）」「事件将在保留期后放弃」。
  - 暂存不挡同一流后面的事务（§6.2：`applied_q` 停在它前面，后面的进 `sync_applied_extra`）。

平时按变更流增量读；`atm-relay` 长轮询 `POLL_LONG`，AyanamiCloud 定时 `POLL`；另外每天对一次清单与自己的流水位。

### 6.11 满额自动清理（N4）

```text
用量 = max(字节 / 配额字节, 文档数 / 配额文档数)，按文档列表的 size_bytes 统计（中继按原文计，documents.ts:267）
用量 ≥ CLEAN_START，或收到 507 → clean(until 用量 < CLEAN_STOP)

clean():
  步骤 1（只删除，不占空间；GC_GRACE 按 1 小时）:
     删除已被当前清单覆盖的日志（不等所有机器应用）；按 §6.9 删除不被引用的分区、B 对象、大镜像块
  if 剩余空间 < MAINT_RESERVE: 暂停非用户上传（历史回填、检查点换代），用户与 Agent 的写入照常尝试上传
     if 步骤 1 后仍 < MAINT_RESERVE: 状态 SYNC_MAINT_SPACE_LOW，每 QUOTA_RETRY 重试，停止
  步骤 2（推进历史水位，一次一个分区）:
     T' = min(base.T + T_STEP, 刚好回到 CLEAN_STOP 所需的水位)
     for 含 $conf / $vers / $hev 的每个分区（按 t、pre 顺序）:
        写去掉 < T' 条目的新分区（新地址）→ CAS 清单（parts 换这一个、T = T'）→ 删旧分区（它刚被自己的 CAS 换掉，§6.9）
  不可清: 每个单元的当前头版本、只增事实、ack、ali、会话存根、未覆盖的日志
  可清的都清完仍超额: 状态 SYNC_QUOTA_CURRENT_EXCEEDED，每 QUOTA_RETRY 重试
```

- `T` 没有「至少保留最近多久」的下限：只要还超额，历史可以一直清到最新（N4：从最旧开始清，不停止上传；R1-P1-13）。不可清的只有上面那一行。
- 「已追平且看到用量越过水位」的任一机器都可以发起；清单 CAS 保证同一时刻只有一个结果生效，输的一方重读后发现已低于水位就停。
- 其他机器读到 `T` 前进：界面一条提示（ADR §7.5 原文），brief 不提示；之后任何机器写检查点都遵守 `T`。

### 6.12 领取文档

```text
online = 最近 ONLINE_WINDOW 内与中继有成功往返
claim(task, session, op):                         // start、claim、takeover_stale；已同步项目
  本地预检（状态机、may_modify、完成门）
  if ¬online: 本地落账; sync_claims ← UNCONFIRMED; return
  rev = sync_claims.doc_revision ?? 0
  for attempt in 0..=CLAIM_RETRIES:
    r = PUT k/<E> {site, inc, session, op, hlc} expected_revision = rev    // 超时 CLAIM_TIMEOUT
    成功 → sync_claims ← HELD(doc_revision); 本地落账; return
    409, current 有效（current.updated_at + CLAIM_LEASE > 当前中继时间）:
        current 属于本会话且同 op → 当作成功
        否则 → TASK_ALREADY_CLAIMED（details.site/siteName）
    409, current 过期 → rev = current.revision; 继续
    超时、网络错误、5xx、429 → 本地落账; UNCONFIRMED; return
  TASK_ALREADY_CLAIMED
续租: 上传包含该任务租约续期的事务时，用 doc_revision 重写领取文档（409 → 被接手，状态改 RELEASING，不再写）
删除: 完成、释放、取消后空闲时，用 doc_revision 删除（409 不删）；重启时删除本机写过、本机副本里已没有对应领取的文档
UNCONFIRMED 联网后: 文档空闲或过期 → 写上自己；有效且属于别人 → 两边都领了，不回滚，由 wis 的较新一次决定
```

### 6.13 范围开关（N6）

- 改范围是对 `cm.policy` 的 CAS：`policy.gen + 1`。各机器读到后更新 `sync_scope`（行存在 = 捕获）。
- **关闭**：本机把该范围每个单元的 `(rev, digest)` 写进 `sync_scope_baseline`，然后删 `sync_scope` 行。离线机器按旧策略继续上传的事务照常接收；检查点按发布时的 `policy` 决定是否包含。
- **打开**：插 `sync_scope` 行；对该范围每个本机单元：`digest(当前镜像) == baseline.digest` → 用 baseline 的原 rev 重新发布（补发，§6.1.4）；否则作为新写入（hlc 取打开时）。用完删 baseline。「会话与时间线」打开时把本机历史事件回填进 `sync_history_events` 并上传（`$hev`，确认框先显示条数与估计大小）。

### 6.14 生命周期

#### 6.14.1 发布、订阅、合并

- **发布**（原机器）：前置检查（§6.7.1）→ 写 `code/<C>`（CAS 0）→ `p/<P>/m`（CAS 0，`home` = 本机 site）→ 一个本地事务里：`projects.home_site`、`sync_projects`、给迁移前的评审请求补摘要（§4）、插 `sync_scope` → 把现有全部条目作为初始事务（按单元分批，每批一个本地事务）flush → 上传 → 发布第一代清单。
- **订阅**：读 `m` → 本地没有同 ID 项目：用同 ID、同代码建项目行（`lifecycle = ACTIVE`，其余 NOT NULL 列按新建项目的默认值），「待绑定路径」→ 安装检查点（§6.8）→ 读日志（§6.10）。
- **合并**（D4，同代码不同 ID）：ADR §5.2 的五步在一个本地事务里，`local_no += (site + 1) × NO_SEGMENT`，同事务给迁移前的评审请求补摘要；对照写成 `ali` 事实（`src = MERGE`）。合并后的全部行作为本机写入 flush。

#### 6.14.2 化身

宿主启动：生成新 `inc`，CAS 名册里本机号的 `inc`；在一个写事务里把 `sync_outbox` 里 `state = PENDING` 的记录按 `seq` 顺序改写到新流（新 `stream`，`q` 从 1 起，记录内容里的 `q` 同步改写；`hlc`、rev、事件 ID 都不变），同时改写 `sync_space.inc`。**旧流在 `sync_streams` 里的 `applied_q` 不变**（它是本机在旧流里分配过的最大 `q`，§6.9 退休要用）。旧 `(stream, q)` 若已被本机发布的清单覆盖，它的效果已在检查点里，新流里的同一事务被接收方按 rev、事件 ID 去重。

#### 6.14.3 克隆检测

运行中的进程读名册时，发现本机号的 `inc` 不是自己的：另一个进程在用同一机器号。本进程：注册为新机器（新 site），把本次启动以来自己新建的可编号条目改到新编号段（每条一次改号写入，`ali` 带 `src: "RENUMBER"`），界面提示一次（ADR §9）。

#### 6.14.4 退出与重新加入（N3）

ADR §9 的七步。实现要点：

- 切面、收尾的每一批都是默认预算的小事务（按单元分批，每批不超过 500 个单元）。
- 收尾的「不同」分支在**同一事务**里把本机行、`sync_heads`（rev、base、cr、镜像）换成云端头版本，并存 `sync_conflicts(source = 'REJOIN', publishable = 0)`：本机差异只在本机可找回，不发布（与 ADR §9 第 4、6 步一致）。
- **时钟**：收尾把云端头版本写进本机原始状态，属于 §2.3.1 的吸收路径：每个收尾事务在写入前调用 `sync::absorb_hlc(tx, 这一批云端版本的最大 hlc)`，并且不调用 `tx_hlc`；拉取阶段已经吸收过也照做（幂等）。之后的本机新写入在另外的事务里分配，必然更大。WI-09 按路径验收：收尾后立即修改同一单元，新版本胜出。
- 隔离的旧操作在 `sync_quarantine`，界面「未上传的旧修改」可查看、可「恢复这一版」（新写入）。

#### 6.14.5 从云端删除项目

USER_ONLY。`m.deleted = true`（CAS）→ 各机器看到后 `sync_projects.state = DETACHED`、删 `sync_scope` 行 → 发起方删除 `p/<P>/` 下全部文档与 `code/<C>`。永久删除（`store/src/purge.rs:416`）在项目仍是 `ACTIVE` 或 `PAUSED` 同步状态时拒绝。

### 6.15 撤销与换钥（D5）

#### 6.15.1 发起方

`sync_rekey` 记每一步，中断后从断点继续。

```text
0 尽力追平（最多 REKEY_CATCHUP）: 读旧空间清单与日志并应用；读不到、暂存、仍在变化都不阻止
  确认框: 「旧空间最新检查点 <cm.at>，本机已应用到 <本机最新应用事务的 hlc 时间>，另有 N 条无法读取」；
          旧空间读不到时显示「最新差额未知，最后一次成功读取是 <时间>」，不把未知显示成零
1 冻结（一个写事务）: 停止拉取与应用旧空间；B = 本机已应用集合（每个项目：sync_streams.applied_q + sync_applied_extra，
  含本机自己的流）；算 B 的明文大小，超过 §5.12 上限 → 回滚、REKEY_BOUNDARY_TOO_LARGE；
  同事务把原始状态（sync_heads、sync_acts、sync_rows、可发布冲突、版本元数据、历史事件）拷进 sync_rekey_snapshot，
  B 写进 sync_rekey.b_json；sync_space.state = REKEYING
2 写 <旧D>/revoked（尽力；失败记日志稍后重试，不挡后续步骤）
3 建新空间: 新 spaceId、新密钥；名册 = 旧名册里未撤销的机器（nextSite 照旧，被撤销的号不复用）；
  每个项目: 用快照写分区（新地址）→ 写 B 对象（§5.12）→ 写清单 {gen: 1, rg: 0, cov: {}, parts, policy: 旧 policy, T: 旧 T, maxNo: 旧 maxNo, rekey: {…}}
4 切换（一个写事务，§6.15.3 的逐表规则）: 本机就是 B 的来源，原始状态不需要重建、也不需要吸收 HLC（快照里的版本都是本机已见过的）；
  sync_space 换成新空间与新化身（hlc 保留，§2.3.1），冻结之后的本机事务重编进新流（q 从 1 起）；
  每个项目 (installed_space, basis_gen) = (新空间 ID, 1)；删除 sync_rekey_snapshot
5 生成新配对码（atmd1:）
6 满 REKEY_OLD_KEEP 或全部保留机器写了 moved: 删除旧空间文档（尽力）
```

#### 6.15.2 保留机器（R6-P2-02、R1-P1-12）

```text
粘贴新配对码后:
  切面（写事务）: 停止读写旧空间；sync_reconcile ← 每个单元的本机镜像；sync_projects.state = REKEY_CUT
  准备（事务外，可以很久）: 下载新空间清单、分区、大镜像块、B 对象，校验；算出 new_raw = 新空间检查点的原始状态；
       记 prepared_seq = 此刻发件表最大 seq，own_prefix = 发件表里 seq ≤ prepared_seq、且 ¬covered(B, stream, q) 的记录
  重建（一个写事务，store.submit_with(REBUILD_BUDGET)，engine.rs:523-542；持写锁，期间没有别的本机写入）:
       own = own_prefix ∪ 发件表里 seq > prepared_seq 的全部记录（准备期间提交的新写入，在锁内重新读取）
       own 里的每条记录**去掉带 fw 的 op**（转发的内容不是本机写的，§6.1.4）；去掉后为空的记录丢弃（R2-P1-07）
       g = applying_guard
       按下面的顺序（R2-P2-01）:
       ① 清旧空间的本地状态：§6.15.3 表里标「先清」的各表（sync_inbox、sync_streams、sync_applied_extra、sync_claims、
          sync_known、sync_history_events）
       ② 原始状态（sync_heads、sync_acts、sync_rows、sync_versions）与业务行 ← new_raw（物化 §6.2）；
          sync::absorb_hlc(tx, new_raw 里全部 rev 与 $hev 的 hlc 最大值)（§2.3.1，R3-P1-03）
       ③ sync_space 换成新空间、新化身；own 的记录按 seq 顺序重编进本机新流（q 从 1 起，记录内容同步改写），state = PENDING
       ④ 以新流身份逐条应用 own（§6.2 的 blocked 与物化）：能应用的计入本机新流的已应用集合（applied_q 或 extra）；
          不能应用的在（刚清空的）sync_inbox 里以新 (stream, q) 记为 STAGED，保留诊断，不计入已应用
       ⑤ 投影与进度全量重算（§6.5）；切面镜像与重建结果不同的单元 → sync_conflicts(source = 'REKEY', publishable = 0)
       ⑥ §6.15.3 表里其余各表；sync_projects.state = ACTIVE、(installed_space, basis_gen) = (新空间 ID, 所用清单的 gen)
       同事务核对：own 的每条记录在发件表里有新 (stream, q)，且要么已应用、要么在 sync_inbox 里 STAGED
       drop g；提交
  超出 REBUILD_BUDGET → 整体回滚，仍是 REKEY_CUT（可恢复）；本机照常写（新写入进发件表，下次重建时在锁内一并读到）；
       界面「正在切换到新空间，稍后自动重试」；按 1、2、4、8…分钟退避，最长 1 小时
  提交之后: 上传（事务外）；最后写 <旧D>/moved/<site>
```

- **时钟**（R3-P1-03）：② 的吸收在 ③～⑤ 之前、在同一个事务里，`sync_space` 换空间时 `hlc` 保留原值（§2.3.1），所以重建提交后的第一次本机写入分配的 HLC 大于 `new_raw` 里的任何版本，与安装检查点（§6.8）的因果保证相同。④ 应用 own 不需要另行吸收：own 是本机写的，HLC 本来就不大于 `hlc_last`。§10.6 有「own 为空、新快照 HLC 超前」的向量。
- 「切换空间」「重编待发记录」「换化身」在同一个提交里完成，提交后崩溃也不会留下「已重建、未重编」的状态；提交前崩溃则什么都没发生。
- 判断「在不在 B 里」用 `covered(B, s, q)`；B 里没有的流当作全部不在 B 里；重复应用是幂等的。
- 准备阶段的工作量不计入写锁；锁内只做落库。
- `REBUILD_BUDGET`、`INSTALL_BUDGET` 是**回滚阈值**，不是持锁时长的硬上限：`run_write` 在作业返回后才判断耗时，预算解除之后才 `commit`（`engine.rs:743-756`），所以纯 Rust 计算与提交本身可以让持锁时间超过预算。WI-15 记录代表性大项目在重建与安装两种场景下的总持锁时间（计算、SQL、提交、回滚），并验证期间其他写请求的排队表现（R2-P2-03）。
- 本机行里不复制的列（如 `source_quick_id`）在重建时保留本机值，不被 `new_raw` 清空（R2-P2-02）。

#### 6.15.3 切换空间时的逐表规则（R1-P1-11）

发起方第 4 步与保留机器重建的同一个事务里执行。原则：**旧空间里 B 之外、别人的东西，不得经任何发布路径进入新空间。**

| 表                                                      | 处理                                                                                                                                                            |
| ------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sync_heads`、`sync_acts`、`sync_rows`、`sync_versions` | 保留机器：换成新空间检查点的原始状态，再叠加 own；发起方：本来就等于 B 的折叠加冻结后的自有事务，不动                                                           |
| `sync_known`                                            | **先清**，再按新的原始状态重建                                                                                                                                  |
| `sync_inbox`                                            | **先清**：旧空间的 RECEIVED、STAGED、APPLIED 一律删除（不在 B 里的暂存事务本来就没有进入本机状态，删除后也不会再被重试）；之后只放 own 里暂存的记录（新流身份） |
| `sync_streams`、`sync_applied_extra`                    | **先清**：删除旧空间的全部流（B 另存）；之后只有本机新流                                                                                                        |
| `sync_outbox`                                           | 在 B 里的记录删除；不在 B 里的去掉 `fw` op 后作为 own 重编进新流（§6.15.2 ③）；只剩 `fw` op 的记录删除                                                          |
| `sync_conflicts`                                        | 保留；`MERGE` 来源里，`lost_rev` 或 `won_rev` 不在重建后的 `sync_versions`（新检查点的 `$vers` 加 own）里的，改成 `source = 'REKEY'`（随之 `publishable = 0`）  |
| `sync_history_events`                                   | **先清**，再按新空间检查点的 `$hev` 与 own 的事件重建                                                                                                           |
| `events`（业务表）                                      | 不删（本机时间线连续）；从旧空间 APPLIED 但不在 B 里的事务带来的事件 ID 写进 `sync_excluded_events`，任何回填、发布都跳过它们                                   |
| `sync_claims`                                           | **先清**（旧空间的领取文档作废）                                                                                                                                |
| `sync_aliases`、`sync_conflict_acks`                    | 按新的 `sync_rows` 重建                                                                                                                                         |
| `sync_reconcile`                                        | 切面用完后清空                                                                                                                                                  |
| `sync_scope_baseline`、`sync_quarantine`                | 只在本机，保留                                                                                                                                                  |

三条可能绕回的路径都被堵住：检查点只发 `publishable = 1` 的冲突与不在 `sync_excluded_events` 里的事件；旧空间的暂存事务随 `sync_inbox` 一起删除，不会在以后的 `apply_ready()` 里落库；本机转发过的 B 外远端版本带 `fw`，不算自有操作（§6.1.4）。验收（WI-09）分别覆盖这三条路径，以及「own 里有依赖被剔除的转发内容的本机写入 → 整事务暂存」。

### 6.16 中继丢数据或回滚

检测（任一触发核对）：410；清单修订号或 `cov` 比本机已知的旧，或 `gen` 小于本机 `basis_gen`；自己的批或段 404；每天一次的水位核对。补传：本机仍保留的自有事务里，云端缺的重新上传（同流同 `q`，内容相同）；清单落后的，由已追平的机器以本机状态重新发布一代（`gen` 取 `max(本机已知 gen, 云端 gen) + 1`，`rg` 取这个新 `gen`：回滚后谁缺什么无从判断，一律让其他机器重装）。更旧的备份造成的缺失按不承诺 6。

### 6.17 协议等级

- 名册 `level` 与每台机器生效的 `[min, max]`（§5.3）始终满足 ADR「协商」的 `max(min_i) ≤ level ≤ min(max_i)`（只算未撤销的机器），`level` 不降。`want` 是机器登记的「程序已改成这个范围、尚未生效」（R6-P1-02）。
- **本文所有「读名册」都指：读到后先调用下面的 `reconcile`，在它之后才做加入、`require_level`（§6.17.1）、化身登记等任何别的名册判断**（R7-P1-02）。CAS 409 后重读，从 `reconcile` 重算，不复用冲突前的名册。

  ```text
  reconcile(roster, P = 本机程序支持的 [min, max]) -> roster':
    ① 本机声明对齐实际能力（本机已在名册里、未撤销时）:
         if P == 自己的生效 [min, max]: 删掉自己的 want     // 回退到生效范围：撤回过期的 want
         else: 自己的 want = P                               // 升级、降级或改主意，都覆盖旧 want
    ② 提交（任何机器都做，内容只取决于名册）:
         E_i = 未撤销机器 i 的 want（有的话），否则它的生效范围
         [lo, hi] = [max E_i.min, min E_i.max]
         if lo ≤ hi 且 hi ≥ level:
             每台有 want 的：生效范围 = want，删掉 want；level = max(level, lo)   // 一次 CAS，不降级
    ③ roster' 与 roster 不同 → PUT expected_revision = R；409 → 重读，从 ① 重算
    ④ 本机只在 level ∈ P 时同步；否则停止同步（本机照写，等于离线）：
         P.max < level → SYNC_UPGRADE_REQUIRED；否则 SYNC_LEVEL_INCOMPATIBLE（指出 E 里不兼容的机器）
  ```

- **加入**：在 `reconcile` 之后的名册上，同一次 CAS 里取 `site`、登记自己（生效范围 = 本机程序范围 P，没有 `want`），并按 ADR 选定 `level`：只看**生效范围**（含自己），当前 `level` 在公共范围内就不变，不在但有更高的公共等级就抬到满足全体的最小等级，没有就拒绝加入（`SYNC_LEVEL_INCOMPATIBLE`，指出要升级哪一台）。别人未生效的 `want` 不参与加入的判断，但之后的 ② 会把加入者算进去。
- **为什么这样收敛**：
  - 生效名册任何时刻都满足约束：① 只改 `want`；② 只在交集里有 `≥ level` 的等级时一次换掉全部 `want`，新 `level = max(level, lo) ≤ hi`。
  - 名册里的 `want` 都是本人的当前能力：每台机器每次读名册都先做 ①，所以过期的 `want`（例如升级后又回退）在这台机器下一次读名册时撤回；在它撤回之前，别的机器可能已按它提交过，这与「机器装了新程序、登记后又卸载」等价，属于 ADR「某台机器降级到 `max < L`，停止同步」的既有情形。
  - 不会永久互相等待：所有未撤销机器的实际能力有 `≥ level` 的公共等级时，最后一台写入 `want` 的那次 CAS 就满足 ②。
  - 长期不升级（或不再上线）的未撤销机器会让 ② 一直不满足；提示里点名它，处理办法是升级它或撤销它（撤销后它不参与 `E_i`）。
- 发版建议：新等级先发兼容新旧等级的过渡版本（`[1, 2]`），**所有仍参与的机器都装上过渡版本之后**，再抬等级或发只支持新等级的版本，途中就不会有机器停止同步；部分机器跳过过渡版本时，仍按上面的规则收敛，只是中途会停。
- 等级 1 = 本文；等级 2 = 等级 1 加能力 `vault1`（由 ADR-020 / `docs/secrets-vault.md` 定义）。之后每个等级定义一组能力名；写入方只用 `≤ level` 的能力，事务里用到的高于 1 的能力写进 `crit`。
- 读到 `v` 不认识的文档：可变文档（名册、清单）→ 停止同步并提示升级；不可变对象（批、分区）→ 按 `LEVEL` 暂存（批）或停止使用这一代清单（分区），等升级。

#### 6.17.1 按功能抬等级（公共入口）

ADR §「协商」的「升级」一条的实现入口，供打开同步、启用某项需要更高等级的功能（例如 ADR-020 的密钥库，等级 2 `vault1`）时调用：

```text
sync::require_level(need) -> Ok | Err:
  roster = 读名册（修订号 R）
  if roster.level ≥ need: return Ok                         // 已满足，不写
  bad = 未撤销机器中 max < need 的                           // 撤销的不算
  if bad 非空: return Err(SYNC_LEVEL_INCOMPATIBLE, 指出 bad 里每一台)   // 不改名册
  PUT roster {…roster, level: need} expected_revision = R；409 → 重读重来
```

- 只升不降、只在全体未撤销机器支持时升，与 ADR 的「升级」完全相同；它只是给「何时升」一个统一的调用点，不新增语义。调用方在 `Err` 时不得启用该功能（也不得写出需要该等级的数据），由调用方决定怎么提示；同步本身照常。
- 与加入的关系：加入仍按上面的规则只选「满足全体的最小等级」，不因本机想用的功能而抬高。加入成功后，若本机启用了需要更高等级的功能，再调用一次 `require_level`（另一次名册 CAS）。两次 CAS 之间别的机器看到的是较低等级，写入方只用 `≤ level` 的能力，所以不会出现看不懂的数据。
- 打开同步（本机加入或创建空间之后，ADR-020 要求的时机）就是一个调用点：`need` = 本机已启用功能所需等级的最大值；等级 1 的功能不需要调用。
- 抬高之后，等级低的新机器加入会因交集为空而被拒（上面的规则），这是 ADR 已有的行为。

## 7. 错误码目录

### 7.1 Agent 可见（`domain/src/error.rs`，写法同现有表 `代码 => HTTP, 可重试, fix 种类`）

只新增一个码，与 ADR §6「错误码 +1」一致；其余情形用现有码加 `details.reason`。

| 代码                          | 定义                   | 何时                                                                                                                               | `details`                                            |
| ----------------------------- | ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| `KEY_AMBIGUOUS`（新）         | `409, false, Call`     | 用对照表里的旧编号写入（合并与相撞改号两种来源，`RENUMBERED`）；项目代码与机器段两种解释（`PROJECT_CODE`）；`~` 后缀匹配到多个候选 | `reason`、`candidates[]`（§6.7.3）                   |
| `*_NOT_FOUND`                 | 现有                   | `~` 后缀与任何候选都不符（§2.11）                                                                                                  | —                                                    |
| `TASK_ALREADY_CLAIMED`        | 现有（`error.rs:151`） | 在线领取输了；领取已指派给别机的任务                                                                                               | `site`、`siteName`；`reason: "ASSIGNED"`             |
| `CLAIM_NOT_OWNED`             | 现有（`error.rs:159`） | 写别机持有的任务；离线两边都领、合并后归另一台                                                                                     | `site`、`siteName`；`reason: "MERGED"`               |
| `INVALID_ARGUMENT`            | 现有                   | `assign_to` 不认识的值；未开启多机同步时带 `assign_to`                                                                             | `problems[].allowed`；`reason: "SYNC_OFF"`           |
| `VALIDATION_ERROR`            | 现有                   | 编号段用尽；同步中改知识 slug                                                                                                      | `reason`: `NUMBER_RANGE_EXHAUSTED` / `SLUG_SYNCED`   |
| `INVALID_PROJECT_CODE`        | 现有（`error.rs:91`）  | 同步语境里新建、导入或改成与已同步项目 `X` 冲突的 `X-S<数字>` 代码（ADR §4）                                                       | `reason: "RESERVED_FOR_SYNC"`                        |
| `USER_AUTHORIZATION_REQUIRED` | 现有                   | Agent 凭证调用 ADR §11 的 USER_ONLY 写接口                                                                                         | —                                                    |
| `INTERNAL_ERROR`              | 现有                   | §6.1.1 守卫：读视图之后又改变了投影                                                                                                | `reason: "SYNC_FLUSH_ORDER"`（只在日志，不外显细节） |

`notice`（不是错误）：冲突、投影修正、结构冲突、改号、异常时间，统一在 brief 与写入回执的 `notice` 数组里，每项 `{code, text}`，`code` 取 `SYNC_CONFLICT`、`SYNC_MERGED_INCOMPLETE`、`SYNC_STRUCTURE_CONFLICT`、`SYNC_RENUMBERED`、`SYNC_CLOCK_ANOMALY`。

### 7.2 协议层（`sync-protocol` 的 `SyncErrorCode`，`sync-protocol/src/error.rs`）

现有八个码照用。新增：

| 代码                         | 含义                                          | 处置                             |
| ---------------------------- | --------------------------------------------- | -------------------------------- |
| `PAIRING_CODE_EXPIRED`       | `atmd1:` 的 `x` 已过                          | 在已加入的电脑上重新生成         |
| `PAIRING_CODE_WRONG_PURPOSE` | 多机入口收到 `atm1:`，或手机入口收到 `atmd1:` | 界面说明用途                     |
| `ROSTER_FULL`                | `nextSite > MAX_SITE` 或名册条目已满          | 换钥（新名册只带未撤销的机器）   |
| `STREAM_CONFLICT`            | CAS 0 遇 409 且解密后内容不同                 | 换 `inc` 重编（§6.10）并检查克隆 |

### 7.3 连接器状态（设置页与托盘；REST `GET /sync/desk/status`）

| 状态                          | 含义                                                        |
| ----------------------------- | ----------------------------------------------------------- |
| `SYNC_OK`                     | 正常                                                        |
| `SYNC_OFFLINE`                | 中继不可达；本机照写                                        |
| `SYNC_PAUSED`                 | 用户暂停                                                    |
| `SYNC_WAITING_DATA`           | 有长期暂存的事务（§6.2）                                    |
| `SYNC_MAINT_SPACE_LOW`        | 维护余量不足，无法自动清理（§6.11）                         |
| `SYNC_QUOTA_CURRENT_EXCEEDED` | 当前数据本身超过配额（§6.11）                               |
| `SYNC_UPGRADE_REQUIRED`       | 空间等级高于本机（§6.17）                                   |
| `SYNC_LEVEL_INCOMPATIBLE`     | 加入时等级没有交集；或按功能抬等级时有机器不支持（§6.17.1） |
| `SYNC_REVOKED`                | 本机已被撤销或看到旧空间撤销标记                            |
| `SYNC_REKEY_IN_PROGRESS`      | 换钥中（发起方或保留机器的重建等待重试）                    |
| `SYNC_INSTALL_TOO_LARGE`      | 检查点在 10 分钟的安装预算内装不完（§6.8）                  |
| `SYNC_PROJECT_NOT_ELIGIBLE`   | 项目编号 ≥ 1,000,000，不能同步                              |
| `SYNC_RESTORE_REFUSED`        | 已同步的项目或知识库不能按范围恢复（N7）                    |

USER 界面的 REST 错误沿用桌面 REST 的错误信封；中继返回的原文不进状态与日志（mobile-sync.md §3 的白名单规则照用）。

## 8. 参考模型

与生产代码无关的纯函数模型。WI-00 只给出定义；可执行的模型（Rust，独立 crate `atm-sync-model`，不依赖 store 与 service）与性质测试是 WI-04 的验收内容，之后各 WI 的生产实现都拿来比对（R1-P2-05）。

### 8.1 类型

```text
Rev   = (hlc: u64, site: u16, digest: [u8; 32])                      // 全序，§2.5
Unit  = (t: UnitType, id: Json)
Ver   = { unit, rev: Rev, base: Option<Rev>, cr: Option<Rev>, body: Img(Map<Col, Value>) | Del }   // L
Act   = { unit, cols: Map<Col, Value> }                              // M
Fact  = { unit, r: Rev, row: Map<Col, Value> }                       // A
Tx    = { project, stream: (site, inc), q: u64, hlc: u64, ltx, ops: [Ver | Act | Fact], ev: [EventId] }
Raw   = { heads: Map<Unit, Ver>, acts: Map<Unit, Map<Col, Value>>, facts: Map<Unit, Fact>, events: Set<EventId> }
Cov   = Map<Stream, (p: u64, x: Set<u64>)>
```

### 8.2 合并

```text
apply_op(raw, v: Ver)  = raw.heads[v.unit] := max_by_rev(raw.heads[v.unit], v)
apply_op(raw, a: Act)  = ∀ c: raw.acts[a.unit][c] := max(raw.acts[a.unit][c], a.cols[c])
apply_op(raw, f: Fact) = raw.facts[f.unit] := raw.facts[f.unit] ?? f
apply_tx(raw, tx)      = fold(apply_op, raw, tx.ops); raw.events ∪= tx.ev
fold(txs)              = txs.fold(apply_tx, Raw::empty)
```

### 8.3 可应用集合（暂存的不动点）

```text
refs(op)            = op 的镜像里按 §4 有数据库外键的引用（Del 与 Act 没有）
exists(raw, u)      = (u ∈ raw.heads 且 不是 Del) 或 u ∈ raw.facts
parts_ok(tx, raw)   = tx 新建的每个业务行，它的组合单元在 fold 后都存在（wic/wis、rr/rrn、rs/rsn）
blocked(tx, raw)    = (∃ op ∈ tx, r ∈ refs(op): ¬exists(raw, r) 且 r 不是 tx 里某个 op 的单元) 或 ¬parts_ok(tx, apply_tx(raw, tx))
applicable(D)       = 最小的 S ⊆ D，使 ∀ tx ∈ D: ¬blocked(tx, fold(S)) ⇒ tx ∈ S
```

`exists` 只增（同步中被引用的单元不会被删除），组合单元的存在也只增，所以 `applicable` 是单调算子的最小不动点，存在且唯一，与到达顺序无关。

`LEVEL`、`BASELINE` 只推迟应用，不改变最终集合，模型不建模。`NUMBER` 暂存**不是**单调的（新事务可能制造或解决相撞），模型不把它放进不动点；性质测试只在「交付集合里的编号相撞都已由改号解决」时比较结果（生成器按 §6.7.2 产生改号），相撞未解决期间各机器可以不同，这是 ADR §9 写明的过渡态（R1-P2-04）。

### 8.4 物化与投影

```text
eff_rr(raw, W)    = argmax_r { f ∈ facts(rr) | f.review_work_item_id = W }                  // 生效请求
eff_rs(raw, R)    = argmax_r { f ∈ facts(rs) | f.request_id = R }                           // 生效提交
verdict(raw, K)   = argmax_r { f ∈ facts(rs) | facts(rr)[f.request_id].parent_checklist_id = K }
stale(raw, K)     = verdict 存在 ∧ verdict.verdict = APPROVED ∧ rr(verdict).digest ≠ ck_digest(raw.heads[ck K])
ok(raw, K)        = (status = SKIPPED ∨ (status = DONE ∧ (¬evidence_required ∨ |evidence| > 0))) ∧ ¬stale(raw, K)
project(raw, T)   = §6.5 第 ③ 步的三条规则，只读 raw
materialize(raw)  = 业务表：每行由组合单元拼成；review_requests 只含 eff_rr，review_submissions 只含 eff_rs；
                    wis 换成 project(raw, T)；computed_progress 沿 effective_tree(raw) 全量计算
```

### 8.5 覆盖、检查点与边界

本节现在没有代码（§12）。

```text
covered(cov, s, q)       = s ∈ cov ∧ (q ≤ cov[s].p ∨ q ∈ cov[s].x)
superset(new, old, ret)  = ∀ s ∈ old: (s ∈ new ∧ new[s].p ≥ old[s].p ∧ ∀ q ∈ old[s].x: covered(new, s, q)) ∨ s ∈ ret
Obs(raw)                 = (raw.heads, raw.acts, raw.facts)        // 当前数据；不含冲突、版本元数据、历史事件、events
checkpoint(raw)          = Obs(raw) 加上受 T 与 180 天约束的历史
rekey_state(B, D, own)   = materialize(fold(applicable({tx ∈ D | covered(B, tx.stream, tx.q)} ∪ own)))
                           // own：保留机器自己的、不在 B 里的事务，同样要过 applicable（缺外键的暂存，不进入）
```

### 8.6 性质

`atm-sync-model` 的用例覆盖 P1～P3、P5、P8、P9；P4、P6、P7 现在没有代码（§12）。

| 编号 | 性质                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| P1   | 收敛：同一交付集合以任意顺序、任意重复应用，`materialize(fold(applicable(D)))` 相同                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| P2   | 幂等：`fold(txs ++ txs) = fold(txs)`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| P3   | 因果：机器看过（应用、安装或换钥重建）版本 v 后写的同单元版本 w，`w.rev > v.rev`（§2.3.1）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| P4   | 检查点等价：`Obs(install(checkpoint(fold(S))) ⊕ 未覆盖事务) = Obs(fold(S ∪ 未覆盖事务))`；历史只要求「T 之后、180 天内的不少」                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| P5   | 投影确定：增量重算的业务表 = 对同一原始状态全量 `materialize` 的结果；「先检查项修改、后审批」与反向、「先领取、后关闭」与反向、改父指针与改权重的各种顺序都相同                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| P6   | 清单单调：任何被接受的清单 CAS 满足 `superset`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| P7   | 换钥边界：保留机器重建后 = `rekey_state`；B 外别人的版本、事件、冲突不出现在新空间的任何对象里                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| P8   | 投影不引入非法组合：没有「DONE 且自身验收项或活动阻塞不满足」「终态带领取」「领取指向已关闭会话」                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| P9   | 唯一约束：任意交付顺序下，物化结果满足 §4 审计表里的全部唯一约束（编号相撞按上文只在已解决时比较）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| P10  | 不漏装：机器离线任意代后读到清单，按 §6.8 判断「不安装」时，本机已拥有这一代快照的全部效果。生成器覆盖「离线期间一条流出现、被覆盖、日志回收、退休」，退休用 §6.9 的生产定义（只由所属机器、要求 `p ≥ F`），不在生成器里预设「列不到日志 = 已覆盖」（R3-P1-01、R4-P1-01）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| P11  | 回收不悬空，两部分，每次中继提交之后检查：① **当前有效清单**（此刻中继上的 `cm`）引用的每个对象都存在；被替换掉的历史清单不在此列，读取方按 §6.10 重来；② 中继上每个批或段，其中**从未被任何一代清单覆盖**的记录（模型里记一个幽灵集合 `EverCovered`）引用的 `o/` 块都存在。生成器把每次上传拆成「请求已发出」与「在中继生效」两个事件，生效可以推迟到发送方重启、换化身、日志回收、流退休、孤儿回收之后的任意时刻；中继按真实语义只检查目标文档的修订号（R3-P1-02、R3-P2-01、R4-P1-01）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| P12  | 读不到外置块时（§6.10 `route`），分三条断言，模型的断言独立计算，不复用生产的 `owned()`：① `SKIP_COVERED` 与 `receive` 跳过已覆盖事务的状态转换相同（入口含当前清单、`ever_p`、已应用去重三种；不断言被范围或历史规则省略的内容在本机）；② 不虚增：`APPLY` 分支计入已应用集合的记录，L 由当前头支配、A 事实存在、M 由当前值支配、事件在事件表里**或**满足 N4 历史省略规则；生成器包含「未覆盖记录丢块、清单不变、缺块 L 已由别的记录得到、同一记录另有可读外置项、内联项与 M」与「只有版本元数据没有头」（R6-P1-01、R7-P1-01、R7-P2-02、R8-P2-01）；③ 有条件解除：在接收方持续运行、时间推进、重试公平执行的前提下，一条记录的全部缺失项都满足解除条件（或出现独立覆盖证明）之后，后续重试最终离开 `MISSING_BLOCK`；只缺事件时，保留期结束是条件成立的时间界限，不是离开暂存的期限；缺 L、A 且范围一直关闭、持有者不上线时允许一直等待。模型分别记录「条件已满足」「已重试并转态」「最终 APPLIED」三件事，不合并断言（R7-P2-01、R8-P2-02）。F4 之外的读取错误不进入 `route`，不改变已应用集合（R8-P3-01） |

生成器：自写、带种子（不加依赖），3 台机器随机操作（离线段、重启换化身、在途上传、删除边、评审请求与提交、并发同一 REVIEW 任务、会话关闭、编号分配与相撞改号、改父指针与权重），随机顺序与重复交付；失败时打印种子与最小化后的操作序列。

## 9. R6-P2 的落点

| 编号     | 规则在哪                                                                                                          | 验收在哪                                                           |
| -------- | ----------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| R6-P2-01 | §6.1.1：读返回视图前 settle；④ 的守卫；评审提交行前移；§6.1.2：base 固定在事务开始，同事务多次 flush 只发最终版本 | WI-03、WI-05、WI-08（首次回执、同 `op_id` 重放、随后读取三者一致） |
| R6-P2-02 | §6.15.2：准备在写锁外，锁内重读尾部写入，重建用 `submit_with(REBUILD_BUDGET)`，超时回到 `REKEY_CUT` 退避重试      | WI-09、WI-15（记录持锁时长）                                       |
| R6-P2-03 | §5.12：B 是不可变多对象，清单只放引用；明文大小可精确计算，冻结事务里检查上限；不截断                             | WI-09（现在没有代码，§12）                                         |

## 10. 向量

### 10.0 本文已实际验证的内容

在会话临时目录里跑过、用完已删除：

- **SQLite 行为**（SQLite 3.50.4，经 C API）：§3.3 的触发器写法（`AFTER UPDATE OF … WHEN OLD.c IS NOT NEW.c` 对「整行回写同值」与「改不复制的列」不标脏；`projects` 用 `NEW.id` 作项目表达式；关系删除用 `json_array` 生成身份；`sync_applying` 存在时不标脏；`BEFORE UPDATE OF slug` 的 `RAISE(ABORT)`）；`update_hook` 能看到触发器插入 `sync_dirty`；`commit_hook` 返回非零会回滚整个事务；flush 清零后正常提交；`INSERT OR IGNORE` + `changes()` 能区分 `sync_applying` 的外层持有者与内层；`json_quote` 对 `"`、`\`、`\b\f\n\r\t`、其他控制字符、`U+007F`、`U+2028`、中文与代理对的输出与 JCS 逐字节相同。
- **字节数**：§5.11 事件载荷表的三行由 Node 24 `JSON.stringify` 与 `Buffer.byteLength` 算出（6,002、4,002、12,002 字节）。
- **向量**：下面 10.1～10.4 由 Node 24 的 `Number.prototype.toString`、`crypto`（SHA-256、HKDF、HMAC、AES-256-GCM）独立算出，与 Rust 实现无关。

### 10.1 JCS 数字（IEEE-754 位模式 → 文本）

| 位模式             | 文本                       | 位模式             | 文本                        |
| ------------------ | -------------------------- | ------------------ | --------------------------- |
| `0000000000000000` | `0`                        | `444b1ae4d6e2ef4e` | `999999999999999700000`     |
| `8000000000000000` | `0`                        | `444b1ae4d6e2ef4f` | `999999999999999900000`     |
| `0000000000000001` | `5e-324`                   | `444b1ae4d6e2ef50` | `1e+21`                     |
| `8000000000000001` | `-5e-324`                  | `3eb0c6f7a0b5ed8c` | `9.999999999999997e-7`      |
| `7fefffffffffffff` | `1.7976931348623157e+308`  | `3eb0c6f7a0b5ed8d` | `0.000001`                  |
| `ffefffffffffffff` | `-1.7976931348623157e+308` | `41b3de4355555553` | `333333333.3333332`         |
| `4340000000000000` | `9007199254740992`         | `41b3de4355555554` | `333333333.33333325`        |
| `c340000000000000` | `-9007199254740992`        | `41b3de4355555555` | `333333333.3333333`         |
| `4430000000000000` | `295147905179352830000`    | `41b3de4355555556` | `333333333.3333334`         |
| `44b52d02c7e14af5` | `9.999999999999997e+22`    | `41b3de4355555557` | `333333333.33333343`        |
| `44b52d02c7e14af6` | `1e+23`                    | `becbf647612f3696` | `-0.0000033333333333333333` |
| `44b52d02c7e14af7` | `1.0000000000000001e+23`   | `43143ff3c1cb0959` | `1424953923781206.2`        |
| `3ff0000000000000` | `1`                        | `3fb999999999999a` | `0.1`                       |
| `3e7ad7f29abcaf48` | `1e-7`                     | `3ff4000000000000` | `1.25`                      |

NaN（`7fffffffffffffff`）、±∞（`7ff0000000000000`）必须报错，不得输出。

**对象排序与字符串**：输入 `{"€":1, "\r":2, "דּ":3, "1":4, "😀":5, "\u0080":6, "ö":7, "a":" \u0001\"\\\t"}`，JCS 输出（转义按 JSON 写出）：

```text
{"\r":2,"1":4,"a":" \u0001\"\\\t","\u0080":6,"ö":7,"€":1,"😀":5,"דּ":3}
```

其中 ` ` 原样输出（不转义），`\u0001` 输出为 `\u0001`，`😀`（代理对 `D83D DE00`）排在 `דּ`（`FB33`）之前：按 UTF-16 码元比较。

### 10.2 单元摘要与检查项摘要

| 输入（JCS 文本）                                                                                                                                        | SHA-256                                                            |
| ------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| `{"d":0,"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1Y2","t":"wic","v":{"acceptance_json":"[]","local_no":2000012,"parent_id":null,"title":"修登录页","weight":1}}`    | `b61399b99d7453d805b354e25ae1b48b0bf2d7a78636c2cdc08195ca6d2dd757` |
| `{"d":0,"id":"01JFZ8M2Q4G7R5T6Y8V9W0X1Y2","t":"wis","v":{"assigned_site":null,"phase":"IN_PROGRESS","reported_progress":0.1,"status":"IN_PROGRESS"}}`   | `32e2471e2a12b3a9d0fee04775db2d402af3c6fc6a0e00688a8633622bd90486` |
| `{"d":1,"id":["01JFZ8M2Q4G7R5T6Y8V9W0X1Y2","01JFZ8M2Q4G7R5T6Y8V9W0X1Y3","BLOCKS"],"t":"rel","v":null}`                                                  | `c5eb91ad42daca57fa212f3cad51727c071d10dc0791293ee4cbbd59f6a7621c` |
| `{"d":0,"id":"rust-errors","t":"kb","v":{"archived":0,"snapshot":{"bodyMarkdown":"a\nb","origin_id":"01JFZ8M2Q4G7R5T6Y8V9W0X1Y4","title":"错误处理"}}}` | `8ad3589e470c2ed4479fe6cc8758fbdc8342fcb9288751a186c370227f36d90f` |
| `ck_digest`：`{"evidence_required":1,"kind":"ACCEPTANCE","title":"单元测试通过","weight":1}`                                                            | `8e2e0f6da885286499913658b9cc24f9fc1b66c070326d613215def40c1086d5` |
| `ck_digest`：`{"evidence_required":0,"kind":"ACCEPTANCE","title":"Docs updated","weight":2.5}`                                                          | `da49c93191a859dd40dd608fdbc51548c31e6728e2840a0bbf43d059e2a3ab17` |

（表里 `a\nb` 是 JCS 文本中的两个字符 `\` `n`。）

### 10.3 密钥与哈希名

测试密钥 = 字节 `00 01 02 … 1f`（base64url `AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8`），salt `atm-desk/v1`：

| 项                                                 | 值                                                                 |
| -------------------------------------------------- | ------------------------------------------------------------------ |
| `aead`                                             | `e5ec08fee7ff223c789f793dd966c50db51e9fcf875c0d49536803ea97a2fc68` |
| `names`                                            | `17c5d7bf8a3518b41e04aa3b79e4f05ec097fd0e61065296305ae25ef82f57df` |
| kid                                                | `c9943660`                                                         |
| `P`（项目 `01JFZ8M2Q4G7R5T6Y8V9W0X1Z0`）           | `f88e8c70446df724a856`                                             |
| `C`（代码 `ATM`）                                  | `12de970f64e2f2d9dd09`                                             |
| `E`（项目同上、任务 `01JFZ8M2Q4G7R5T6Y8V9W0X1Y2`） | `9a4f53d7dcf489735f84`                                             |

### 10.4 信封 v2（单片、不压缩、固定 IV，封装结果唯一）

- 逻辑键：`atm2/0123456789abcdef01234567/p/f88e8c70446df724a856/m`；IV：`000102030405060708090a0b`；密钥同 10.3。
- 明文：`{"v":1,"k":"m","id":"01JFZ8M2Q4G7R5T6Y8V9W0X1Z0","code":"ATM","home":0,"deleted":false}`
- 第 0 片：

```json
{
  "v": 2,
  "kid": "c9943660",
  "iv": "AAECAwQFBgcICQoL",
  "z": 0,
  "n": 1,
  "d": "d9585c5806722016",
  "c": "6DgSJ9Ht7XeN0ToCAS7NM0G4hghiSjheSm4NNche-clNDyN9TKWt8MbFIKTAmi_XcNMhPAOZNc8AwS9oeBJ1te5Iz1B9WJNe3Y7I9VwoWTQf766k4hYbY8Y6dZ-FskA9TAOUicWfAA"
}
```

压缩与多片对象的封装结果依赖 deflate 实现，不唯一，只做「解得开」向量：WI-06 用 Node 生成（与 `crypto.ts` 现有向量同一做法），Rust 解开并核对明文。

### 10.5 编码与编号（手算）

| 项              | 输入                                                                                                     | 期望                                                                                        |
| --------------- | -------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| rev 排序        | `…0001.0000000a.<d>` 与 `…0001.00000002.<d>`（hlc 相同）                                                 | S10 的 rev 较大（字符串比较与数值比较一致）                                                 |
| rev 排序        | `000000000000ffff.…` 与 `0000000000010000.…`                                                             | 后者较大（计数进位）                                                                        |
| `local_no` 拆分 | home = 0：`12`；`2000012`；`10000999999`                                                                 | `(0, 12)`；`(1, 12)`；`(9999, 999999)`                                                      |
| `local_no` 非法 | `1000000`（n = 0）；`10001000001`（s = 10000）                                                           | 数据错误                                                                                    |
| 格式化          | home = 2，`local_no = 12`，`AK = ∅`                                                                      | `ATM-T-0012`                                                                                |
| 格式化          | home = 2，`local_no = 12`，`AK ∋ ATM-T-0012`                                                             | `ATM-S2-T-0012`                                                                             |
| 格式化          | `local_no = 2000012`，`AK ∋ ATM-S1-T-0012`，持有者 ID `…7RX4QD`，另一候选 ID `…K2M9QF`                   | `ATM-S1-T-0012~7RX4QD`                                                                      |
| 后缀加长        | 两个候选 ID 末尾 6 位相同、第 7 位不同                                                                   | 后缀取 7 位                                                                                 |
| 解析            | home = 2：`ATM-S2-T-12`                                                                                  | `local_no = 12`，不歧义                                                                     |
| 解析            | `AK ∋ ATM-T-0012`，写入 `ATM-T-12`                                                                       | `KEY_AMBIGUOUS`（`RENUMBERED`）                                                             |
| 解析            | `ATM-S1-T-0012~7rx4qd`                                                                                   | 转大写后后缀匹配持有者                                                                      |
| 解析            | `ATM-S1-T-0012~ZZZZZZ`                                                                                   | `WORK_ITEM_NOT_FOUND`                                                                       |
| 规范化          | `atm-s01-t-12`、`ATM-S1-T-000012`、`ATM-S1-T-0012`                                                       | `canon` 都是 `ATM-S1-T-0012`；`AK ∋ ATM-S1-T-0012` 时三者写入都 `KEY_AMBIGUOUS`（R2-P1-01） |
| 规范化          | `ATM-T-12`、`atm-t-00012`                                                                                | `canon` 都是 `ATM-T-0012`                                                                   |
| 规范化          | 记录 `ATM-D-7`                                                                                           | `canon` 是 `ATM-D-007`                                                                      |
| 后缀出口        | 候选 `01JFZ8M2Q4G7R5T6Y8V9W0X1Y2`（持有者）与 `01JFZ9AAAAG7R5T6Y8V9W0X1Y2`，末尾 11 位都是 `6Y8V9W0X1Y2` | 输出 `ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2`（R2-P1-02）                                           |
| 解析            | `ATM~01JFZ8M2Q4G7R5T6Y8V9W0X1Y2`                                                                         | 按 ID 定位，不论是否在歧义里                                                                |

### 10.6 覆盖与 B 大小

`covered`、`superset` 与 B 明文各行现在没有代码与向量文件（§12）。

| 项            | 输入                                                                                                                                                                                              | 期望                                                                                                                    |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| `covered`     | `cov = {s: (p 10, x {12, 15})}`：q = 10、11、12、16；流 t：q = 1                                                                                                                                  | 真、假、真、假；假                                                                                                      |
| `superset`    | old `{s: (10, {12})}`，new `{s: (12, ∅)}`                                                                                                                                                         | 真                                                                                                                      |
| `superset`    | old `{s: (10, {12})}`，new `{s: (11, ∅)}`                                                                                                                                                         | 假（12 丢了）                                                                                                           |
| `superset`    | old `{s: (10, ∅), r: (5, ∅)}`，new `{s: (10, ∅)}`，`r` 可退休                                                                                                                                     | 真                                                                                                                      |
| 是否安装      | `installed_space` 为空；清单 `cov = {}`、`parts` 非空；没有任何日志                                                                                                                               | 必须安装（R2-P1-04）                                                                                                    |
| 是否安装      | 基础 `(当前空间, 7)`；清单 `gen 9, rg 5`；已应用集合 ⊇ `cov`                                                                                                                                      | 不安装，`basis_gen := 9`                                                                                                |
| 是否安装      | 基础 `(当前空间, 7)`；清单 `gen 9, rg 5`；已应用集合缺 `cov` 里的 `(s, 12)`                                                                                                                       | 必须安装                                                                                                                |
| 是否安装      | 基础 `(当前空间, 7)`；清单 `gen 9, rg 8, cov = {}`；没有任何日志                                                                                                                                  | 必须安装（R3-P1-01：离线期间流 s 出现、被覆盖、回收、退休）                                                             |
| 是否安装      | 基础 `(当前空间, 8)`；清单 `gen 9, rg 8`；已应用集合 ⊇ `cov`                                                                                                                                      | 不安装，`basis_gen := 9`                                                                                                |
| 发布 `rg`     | base `gen 9, rg 5, cov {s, t}`；`s` 可退休；本机 `A` 另有早已退休的 `u`                                                                                                                           | 新清单 `gen 10, rg 10, cov {t}`                                                                                         |
| 发布 `rg`     | base `gen 10, rg 10, cov {t}`；本机 `A` 另有早已退休的 `s`、`u`                                                                                                                                   | 新清单 `gen 11, rg 10, cov {t}`（再次略去不推进 `rg`）                                                                  |
| 重建时钟      | 保留机器 `hlc_last = 0x0190000000000000`；own 为空；`new_raw` 最大 HLC `0x0191000000000005`；本机墙钟落后                                                                                         | 重建后 `hlc_last = 0x0191000000000005`；随后改同一单元，新版本 HLC ≥ `0x0191000000000006`，在其他机器上胜出（R3-P1-03） |
| 退休          | 本机 S1 的旧流 `s`，本机 `applied_q(s) = 12`；base `cov[s] = (12, ∅)`；`b/s/`、`g/s/` 无文档                                                                                                      | `retirable`；新清单删掉 `s`，`rg` 推进                                                                                  |
| 退休          | 同上，但 base `cov[s] = (11, ∅)`（`q = 12` 的批发出后进程重启，尚未落地）                                                                                                                         | 不退休（R4-P1-01）                                                                                                      |
| 退休          | 流 `s` 属于已撤销的 S3，`cov[s] = (40, ∅)`，无文档；判断者是 S1                                                                                                                                   | 不退休（证明不了全部覆盖，一直留在 `cov`）                                                                              |
| `o/` 回收     | 块 `o/s/12-0`，本机 `ever_p(s) = 11`，`b/s/` 无文档，`s` 化身已结束                                                                                                                               | 不删（R4-P1-01 的时序：q 12 的批可能还在路上）                                                                          |
| `o/` 回收     | 块 `o/s/12-0`，本机 `ever_p(s) = 12`，所在批已回收，`s` 已退休                                                                                                                                    | 可删；之后旧批若落地，读取方按已应用处理                                                                                |
| route         | 新机器 C 在 `s` 退休后首次安装：`ever_p(s) = 0`；`sync_heads` 有 u，头 rev = H ≥ op.r；`sync_rows` 有事实 f；E 在 `sync_history_events`。迟到旧批的 `(s, 12)`：u 镜像块、f 的块、E 的载荷块都 404 | `APPLY`（剔除 u、f、E）；`try_apply` 成功后才计入已应用（R5-P1-01）                                                     |
| route         | 同上，但会话范围关闭，E 不在任何表里，`created_at` 在保留期内                                                                                                                                     | `STAGED(MISSING_BLOCK, {E})`；E 过保留期后变为 `APPLY`                                                                  |
| route         | 同一批另有 `(s, 13)`（克隆写的，未覆盖，块都在）                                                                                                                                                  | `(s, 13)` 单独 `APPLY`，不受 `(s, 12)` 影响                                                                             |
| route         | 未覆盖的 U：外置 L₁ 块 404，本机头 ≥ L₁.r；外置 L₂ 块读到（本机没有）；另有内联 L₃ 与 M                                                                                                           | `APPLY(L₂, L₃, M)`：可读的外置项与内联项一个不少（R6-P1-01、R7-P2-02）                                                  |
| route         | 同上，但本机没有 L₁ 单元的头                                                                                                                                                                      | `STAGED(MISSING_BLOCK, {L₁})`，已应用集合不变                                                                           |
| route         | C 在 records 关闭期间首次安装：`sync_versions` 有 `(u, r)`（来自 `$vers`），`sync_heads` 没有 u；records 重开，持有 u 的机器离线；迟到旧批里 u（rev r）的块 404                                   | `STAGED(MISSING_BLOCK, {u})`：版本元数据不算拥有（R7-P1-01）；持有者回填后解除                                          |
| route         | 同上，回填带来 u 的头 rev = r；记录另有一个 FK 指向尚未到达的单元                                                                                                                                 | 离开 `MISSING_BLOCK`，进入 `try_apply` 后 `STAGED(FK)`：两件事分别断言                                                  |
| reconcile     | `level = 1`，A、B 生效都是 `[1, 1]`；A 程序升为 `[2, 2]`                                                                                                                                          | A 写 `want = [2, 2]`；② 不满足；A 停止同步（`SYNC_LEVEL_INCOMPATIBLE` 指出 B）（R5-P1-02）                              |
| reconcile     | 接上一行，B 程序也升为 `[2, 2]`                                                                                                                                                                   | B 的 ① 写 `want`，同一次 CAS 里 ② 满足：两项生效 `[2, 2]`，`level = 2`，`want` 清空（R6-P1-02）                         |
| reconcile     | 接第一行，A 回退为 `[1, 1]` 并读名册；之后 B 装过渡版本 `[1, 2]`                                                                                                                                  | A 的 ① 删掉自己的 `want`；B 的 ① 写 `want = [1, 2]`，② 得 `[1, 1]`：B 生效 `[1, 2]`，`level` 仍为 1（R7-P1-02）         |
| reconcile     | `level = 1`，A、B 都是 `[1, 2]`；A 程序升为 `[2, 2]`                                                                                                                                              | 同一次 CAS：A 生效 `[2, 2]`，`level` 抬到 2                                                                             |
| 加入          | 名册 A 生效 `[1, 1]` 带 `want = [2, 2]`，`level = 1`；C `[1, 1]` 加入                                                                                                                             | 按生效范围判断，允许加入，`level = 1`；之后 ② 因 C 不满足，A 继续停止，提示升级 C 或 A 回退                             |
| `drop`        | 本机 `A` 有别的机器的流 `u`，`u ∉ base.cov`，`b/u/`、`g/u/` 无文档                                                                                                                                | 新清单不含 `u`，`rg` 不变                                                                                               |
| B 明文（JCS） | 1 条流，`p = 1`                                                                                                                                                                                   | 55 字节                                                                                                                 |
| B 明文        | 1 条流，`p = 2⁵³ − 1`                                                                                                                                                                             | 70 字节                                                                                                                 |
| B 明文        | 1000 条流，`p = 2⁵³ − 1`                                                                                                                                                                          | 47,023 字节（每条 47）                                                                                                  |
| B 明文        | 1 条流 `0000.0000000000000000`，`p = 10`，`x = [12, 15]`                                                                                                                                          | `{"cov":{"0000.0000000000000000":{"p":10,"x":[12,15]}},"k":"B","v":1}`，68 字节                                         |

### 10.7 交付

| 向量文件（`sync-protocol/tests/vectors/desk/`）                                  | 内容                            | 由哪个 WI 交付并在验收里跑 |
| -------------------------------------------------------------------------------- | ------------------------------- | -------------------------- |
| `jcs.json`、`digest.json`、`keys.json`、`envelope_v2.json`、`pairing_atmd1.json` | 10.1～10.4 与配对码四例         | WI-06                      |
| `blocks.json`                                                                    | §5.11 块序号 `k` 与块内序号 `i` | WI-06                      |
| `numbers.json`                                                                   | 10.5                            | WI-01                      |
| `triggers.sql` 与它的断言                                                        | 10.0 的 SQLite 行为             | WI-02                      |
| 参考模型 crate 与性质测试                                                        | §8                              | WI-04                      |

WI-06 的向量由同目录的生成器 `sync-protocol/tests/vectors/desk/gen.mjs` 用 Node 独立算出（`packages/sync-protocol/test/desk-vectors.test.ts` 核对已提交的文件与生成器输出逐字节相同）；`numbers.json` 按 §10.5 手写，由 `domain/tests/numbers.rs` 核对。

## 11. ADR 中被本文澄清的地方

| ADR 位置                                           | 原文的问题                                                                                         | 本文的规则                                                                                                              |
| -------------------------------------------------- | -------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| §1.1 `review_requests`、`review_submissions`，§2.5 | 写成只增集合，但两张表各有一个非主键唯一约束，并发离线时直接插入会违反约束                         | §4：请求、提交都是不可变事实，全部保存；每个 REVIEW 任务、每个请求只物化 `r` 最大的那条；编号是独立单元，改号不影响裁决 |
| §1.1 `agent_sessions`                              | 「范围关闭时只发存根」与整行取较新是同一个单元，打开范围后两种版本会互相覆盖                       | §4：拆成 `ses`、`sesx` 两个单元                                                                                         |
| §1.1 知识条目                                      | 没说改 slug 怎么办；本机 ID 各机不同                                                               | §4、§3.3：同步中拒绝改 slug（服务层与触发器两道）；物化优先用 `origin_id`                                               |
| §1.1 `work_items`                                  | `source_quick_id` 在复制列里，但它有唯一约束、指向不同步的本机快速任务                             | §4：不复制                                                                                                              |
| §5.3、§9 编号相撞                                  | 没说相撞改号产生的旧编号怎么解析，也没说带机器段的保留方怎么写                                     | §2.11：改号来源与合并来源一样进歧义集合；保留方输出 `S<home>` 写法或 `~` + ID 后缀                                      |
| §2.1 `sync_dirty`                                  | 写成带 `deleted` 列的四元组                                                                        | §3.1：不设唯一约束、不带删除标记，flush 读当前行判断                                                                    |
| §9 重新加入                                        | 没说本机差异进不进检查点                                                                           | §6.14.4：`REJOIN` 冲突只在本机                                                                                          |
| §9.5 第 4 步                                       | 没说切换后本机的流怎么编号、旧空间的收件与历史怎么处理                                             | §6.15：切换时换新化身、自有事务重编进新流；§6.15.3 逐表规则                                                             |
| §7.3 退休、§9 成本与上限                           | 「退休流按未覆盖处理是安全的」只对读得到它日志的机器成立；离线期间错过整条流的机器看不出缺它       | §5.7 `rg`、§6.8 基础证明：`cm.rg > basis_gen` 时必须整代安装（R3-P1-01）                                                |
| §9 成本与上限「退休」                              | 「发布检查点的机器」删退休流，以「化身已结束、批与段已回收」判断；结束前发出的批可能晚于回收才落地 | §6.9：只由所属机器、以本机分配过的最大 `q` 证明全部覆盖后退休；`o/` 块只按「曾被覆盖」回收（R4-P1-01）                  |
| §9「协商」的升级                                   | 没说什么时候、由谁调用                                                                             | §6.17.1 `require_level`：打开同步、启用高等级功能时调用，语义同 ADR 的升级                                              |
| §9「协商」                                         | 没说机器程序升级后怎么改登记的范围；直接改可能破坏公共范围约束，拒绝又可能让全部机器互相等待       | §6.17 `reconcile`：先把本机 `want` 对齐实际能力（含撤回），全体兼容时一次 CAS 生效（R5-P1-02、R6-P1-02）                |
| §7.3 回收                                          | 只写了被换掉的分区 7 天后删，没写发布失败留下的孤儿怎么安全回收                                    | §6.9：同内容清单 CAS 作屏障，不依赖时钟；`o/` 块不被新一代首次引用（R3-P1-02、R3-P2-01）                                |
| §7.3 事务记录                                      | 没说大事件怎么放                                                                                   | §5.11：事件载荷超过 `LARGE_MIRROR_BYTES` 外置，不设业务载荷上限（R3-P2-02）                                             |

## 12. 实现后的勘误与澄清

| 位置                                           | 原文                                                                                                                                                                | 现在的规则                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              | 来源                                        |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- |
| §5.8 示例与 op 形状、§5.10、§5.11、§10.7       | 事务记录的外置块写成地址列表（`"o": ["<A>", "<A>"]`）；没写 A 单元的事实能否外置、块明文里的 `i` 与记录级块序号的关系、分区里外置的写法；向量清单没有 `blocks.json` | 记录里的 `o` / `po` 是记录级块序号 `k` 的整数数组（先 `ops` 后 `ev` 连续分配），地址由 `(stream, q, k)` 决定；块明文的 `i` 是所属镜像或载荷内的序号；A 单元的事实同样可外置（`o` + `h` 替代 `a`）；分区里的 `o` / `po` 一律是 `x/<A>` 地址，不引用 `o/` 块；向量加 `blocks.json`，生成器为 `gen.mjs`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | WI-06 代码评审 r1（P2-01）                  |
| §2.11、§6.7.3                                  | `CODE~<ULID>` 写成「任何时候都可以用」；解析函数写作 `ProjectKeys::parse(input, 项目上下文)`                                                                        | 扩展写法（`~` 后缀、`CODE~<ULID>`、`S<n>` 机器段）只在同步过的项目里接受；从未同步的项目保持原行为，报错也逐字节不变。解析函数在代码里叫 `ProjectKeys::parse_key`，与原文的 `ProjectKeys::parse` 是同一个                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | WI-01 代码评审（第 3～5 轮）                |
| §6.2 `BASELINE`                                | 「某个 L op 的 `b` 比本机该单元头版本新，且首次接收不到 `BASELINE_WAIT`」就暂存                                                                                     | 基线版本已经在本机收件表里（收到了、只是自己还暂存着）时不再等：等也等不来更多信息，基线后到时按 `sync_versions` 照样认出是在它上面改的，冲突判定不受影响。否则编号相撞的原事务（`NUMBER`）与以它为基线的改号事务会互相等满 1 小时                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | WI-04 实现                                  |
| §6.2 `blocked` 的顺序                          | `NUMBER` 列在 `INCOMPLETE` 之前                                                                                                                                     | 先判 `INCOMPLETE` 再判 `NUMBER`：编号相撞要看物化后的整行，行不完整时还没有可比的行。两者都只推迟应用，不改变最终结果                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | WI-04 实现                                  |
| §6.2、ADR §2.1「直接改库」                     | 没说在 ATM 之外直接改了库的内容怎么同步                                                                                                                             | 库里是什么就同步什么：已经提交的 `sync_dirty` 行就是「改过、还没发出」。每一轮同步的第一步是 `lifecycle::adopt`，应用收到的记录时碰上新的也先做它：收走这些行，按当前行作为普通修改发出，时间记为收走那一刻；另一台改过同一单元时照常取较新的，另一版进 `sync_conflicts`。ATM 的写入只落账自己标的脏。到不了另一台的：改已有的进度、评审、事件、知识修订的文字，删除（关系除外），不复制的列。改的那台上，派生进度与搜索要等 ATM 下一次处理这个任务才刷新                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               | ATM-T-1381                                  |
| §6.7.2 改号                                    | 「改号事务自带编号单元的完整镜像，任何机器都能独立落库」                                                                                                            | 新建一行要同行的几个单元（`wic` + `wis`、`rr` + `rrn`、`rs` + `rsn`），只带编号单元的改号事务在没见过这一行的机器上会 `INCOMPLETE`。所以改号事务同时原样补发（`fw`）同行单元：让号方在本机业务表里的取头版本，暂存事务带来的取该事务里的 op                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | WI-04 实现                                  |
| §6.7.2 改号                                    | owner 发现本段编号相撞就自动改号                                                                                                                                    | **自动改号暂不启用**（代码里的开关 `AUTO_RENUMBER` 关着，改号代码保留为接口）。同步的用途是同一个人在另一台电脑上接着干活，编号相撞只会来自恢复备份或克隆数据目录；现阶段相撞的事务一律稳定暂存 `NUMBER`（`missing_json` 记着相撞的表、编号、持有者与来者），由「等待中的数据」提示用户处理（WI-11），不消耗计数器、不写改号事务。启用前须先补齐 WI-04 第 1 轮评审 R1-3～R1-8 指出的改号问题                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | WI-04 第 1 轮评审（用户决定收窄范围）       |
| §6.2「物化」、§6.3                             | 没说没胜出的版本要不要重新物化业务行                                                                                                                                | 只按本事务实际改动了原始状态的单元物化：没胜出的版本、同一版本换了 `(stream, q)` 的重复交付都不碰业务行，范围关闭期间本机未发布的修改因此保留（§6.13 重开时照常认出）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | WI-04 第 1 轮评审 R1-3                      |
| §4「知识」                                     | 较旧的版本追加为非头修订；没说修订号与知识库身份                                                                                                                    | 修订号一律取该条目实际最大修订号 + 1（本机编辑也是，乐观锁仍按头版本核对）。本机还没有知识库身份时，第一次收到知识在同一事务里建身份与世代（与第一次写知识、导入知识包同一语义）；目录可见内容（新条目、换头、归档）变了就推进目录序号，重复交付不推进                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | WI-04 第 1 轮评审 R1-1、R1-2                |
| §6.5 业务投影                                  | 四步投影在应用远端与本机写入时都做；①按 `parent_checklist_digest` 判批准过期；会话关闭释放领取                                                                      | **最小实现（ATM-D-796）**：只在应用远端（持有 `sync_applying`）后对实际改动的单元做——②③完成门（原始头 DONE 但检查项未满足或有 ACTIVE 阻塞 → 本机行 VERIFYING、清领取；终态清领取）、整项目重算进度（父指针改了时旧父也要重算，物化后读不到旧父）、刷新任务 / 进度 / 记录的搜索文档。推迟留接口：①（服务层还不写 `parent_checklist_digest`，恒为 NULL，照原文会把每个批准都判成过期）、会话关闭释放领取、`MERGED_INCOMPLETE`、有效图断环（遇环只是不再递归）、本机写入时的投影（服务层同一事务里已算好）                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | WI-05 实现（`service/src/sync_project.rs`） |
| §6.10 上传与读取、§6.8、§6.9、§6.11、§6.16     | 连接器按变更流增量读、先读清单与检查点做覆盖判断；回收、流退休、满额自动清理、410 与每日核对、回滚补传；409 内容不同时换化身重编                                    | **最小实现（ATM-D-796）**：`atm_sync::desk::DeskConnector`。上传：逐流写外置块与批（CAS 0），成功或 409 且解密后逐字节相同 → UPLOADED；409 内容不同时若云端那批是本机这条流从同一 `q` 起、逐条相同的一段（上次写成了没来得及记），认下它覆盖的部分，否则报 `DESK_STREAM_TAKEN`、停止上传。拉取：每轮列在同步的项目的 `b/`，跳过水位以内的批（本机自己的流也列：水位是本机写到的 `q`，中继上比它长就是库退回去过，补回来，之后的写入换一个新化身），读批与外置块交给 `apply::receive`，再逐条 `try_apply`（一条内部错误不挡别的）。轮询间隔 `POLL`，另有 `sync_now`（立即同步）。云端满（507）报 `DESK_QUOTA_FULL` 并提示。清单、检查点与覆盖判断没有代码（见 §5.7 那一行）；推迟留接口：回收与段、流退休、满额自动清理、410 与每日核对、变更流增量读、回滚补传、`MISSING_BLOCK` 补读、换化身重编与克隆识别、中继时间校准、读取重启；配对、加入与订阅归 WI-09                                                                                                                                                                                                                                                                                                                            | WI-07 实现（`sync/src/desk.rs`）            |
| §6.5 ②③ 复核生效状态                           | 原始头 DONE 但检查项未满足或有 ACTIVE 阻塞时，本机行投影成 VERIFYING、清领取                                                                                        | **关闭（协调方决定，ATM-D-796）**：`service/src/sync_project.rs` 的 `GATE_PROJECTION = false`，接收方保持原始状态，代码保留为接口。接力场景用不着这条投影，打开反而会让两台机器看到不同的状态（发送方 DONE、接收方 VERIFYING，例如历史导入的 DONE 任务带着没做完的检查项）。进度重算与搜索刷新照常                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | WI-05 收窄                                  |
| §6.14 生命周期、§5.2～§5.6、§3.1 密钥存放      | 发布、订阅、合并、化身、克隆检测、退出与重新加入（七步）、换钥；密钥「DPAPI 文件」没写具体位置                                                                      | **最小实现（ATM-D-796）**：`atm_sync::desk_admin::DeskAdmin` 与 `atm_store::sync::lifecycle`。开启：本机生成空间与密钥，名册登记本机为 S0，一个写事务里加入空间、订阅全部 ACTIVE 项目与知识库、把现有条目（事件除外）标脏作为初始事务写进发件表，写代码占位与项目清单，上传，起轮询，返回 `atmd1:` 配对码。加入：名册 CAS 登记，读项目清单，本机没有的项目按同 ID、同代码建出（名称由随后的 `prj` 带来），订阅，立即同步一轮。退出：停轮询，删范围、项目 LEFT、空间 PAUSED，删本机的机器空间密钥，本机数据保留。退出后再来（ADR-021，取代 §6.14.4 的七步对账）：清掉上一个空间的收发记账、留着每个条目当初的版本，沿用原来的机器号，两边整个重新发布后照常取较新的（`lifecycle::join_space`、`publish_existing`）。密钥与中继地址在 `<数据目录>/sync/secrets.dpapi.json`（与手机同一个 DPAPI 文件，名字 `desk-relay-url`、`desk-relay-token`、`desk-space-secret`）。入口 USER_ONLY（`sync.configure`、`sync.pairing_create`、`sync.status`）；宿主开着同步就起轮询、退出时停（`runtime/src/entries.rs`）。推迟留接口：合并改号（同代码不同 ID 的项目加入时跳过并列出）、化身重编、克隆识别、换钥与撤销、开启后新建项目的自动发布、设备文档、按单元分批的初始发布、迁移前评审请求补摘要 | WI-09 实现                                  |
| §6.1.2 flush、§6.14.1、ADR §2.1 会话           | `wis` 任何复制列变了都发新版本；发布、订阅只在开启、加入时；超时扫描不区分会话来自哪台电脑                                                                          | **评审 min-r1 修订（ATM-D-796）**：①纯续租（`wis` 相对头版本只改了 `claim_lease_until`）不发新版本，新租约随下一次真正改状态组时带出，离线期间的读取不会让旧状态覆盖另一台的完成（R1-1）。②每一轮同步开头补齐（`sync/src/desk_scope.rs`）：本机 ACTIVE、没有记账的项目订阅并作为初始事务发布；云端有、本机没有记账的项目建出并订阅；本机在同步、云端没有清单的补写代码占位与清单（CAS 0，幂等）；同 ID 非空（`SAME_ID_NOT_EMPTY`）与同代码不同 ID（`SAME_CODE_OTHER_ID`）的跳过并在 `sync_projects` 记 DETACHED，本机内容保留；加入时本机知识库非空同样不订阅（`KB_NOT_EMPTY`）（R1-2～R1-4）。③超时扫描与客户端退出关闭只看本机会话（`origin_site IS NULL`，R1-5）。④远端改任务标题时连同 `DISCOVERED_FROM` 另一端的搜索文档一起刷新（R1-6）。⑤在空间里（ACTIVE）却没有本机同步密钥时，状态与入口报 `DESK_CREDENTIALS_MISSING`；找回密钥的路径归以后的重新加入（R1-7）                                                                                                                                                                                                                                                                                                                 | WI-05/07/09 评审 min-r1                     |
| §6.14 加入、§6.5 领取、ADR §2.1 会话、永久删除 | 加入时按云端清单判断本机同 ID 项目；物化任务整行写状态组；接续入口不区分会话来自哪台电脑；永久删除只看手机同步                                                      | **评审 min-r2 修订（ATM-D-796）**：①重新评估：加入时本机原有的项目（不论有没有内容）在加入空间的同一个事务里一律记 DETACHED，只留在本机；参与同步的只有开启那台的项目、云端拉下来且本机原本没有的项目、加入之后新建的项目。云端项目与本机加入前就有的项目同 ID 时跳过，原因 `SAME_ID_LOCAL`，两边都不动；DETACHED 的永远不会被自动发布（R2-1，取代 `SAME_ID_NOT_EMPTY`）。②项目还在多台电脑同步中（`sync::is_synced`）时拒绝永久删除（`PURGE_DESK_SYNCED`）；补齐遇到墓碑 `internal.purged-project.<id>` 不从云端建回（R2-2）。③物化任务时状态组这次没变、领取仍是本机同一个会话，保留本机的 `claim_lease_until`（R2-4）。④显式接回、`resume:true` 的在线候选、指名接续、按会话写入（含 rebind）、心跳与关闭都只认本机会话（`origin_site IS NULL`）；远端会话报 `SESSION_NOT_FOUND`（`reason: REMOTE_SESSION`），指名接续时新建本机会话（R2-5）                                                                                                                                                                                                                                                                                                                                         | WI-05/07/09 评审 min-r2                     |
| §3 schema、§6.5 领取、ADR §2.1 会话、永久删除  | 远端会话的只读靠各入口自己判断；物化任务时按状态组有没有变决定是否保留本机租约；永久删除的提示列了尚不支持的操作                                                    | **评审 min-r3 修订（ATM-D-796）**：①远端会话改用结构性守卫：迁移 `0003_remote_session_guard.sql` 在 `agent_sessions` 上加 BEFORE UPDATE / BEFORE DELETE 触发器，`origin_site` 非空且项目还有同步范围时，只有应用器（持有 `sync_applying`）能改、能删，其余一律 `RAISE(ABORT)`、整笔回滚；服务层在 `write::internal` 一处映射为 `SESSION_NOT_FOUND`（`reason: REMOTE_SESSION`）。各入口的 `origin_site IS NULL` 判断保留为第一道防线，强制关闭在释放领取之前、刷新 Git 在取目录与写入之前都先拒绝（R3-1、R3-3）。②物化任务时，领取人仍是同一个本机会话、本机租约晚于头版本里的，保留本机租约，其余状态列照常应用；完成、取消、释放、转移领取按远端（R3-2）。③永久删除的提示只给当前能做的操作：先退出多台电脑同步，并说明退出后暂不能重新加入（R3-4）                                                                                                                                                                                                                                                                                                                                                                                                                                    | WI-05/07/09 评审 min-r3                     |
| §6.14 密钥、ADR §10                            | 两套同步各自打开 `secrets.dpapi.json`；没写手机快照怎么跟上远端修改                                                                                                 | **WI-13 最小**：①密钥文件的读改写用整个进程一把锁（手机连接器与多台电脑入口各开一个实例，原来各自的锁挡不住对方，R1-12）。②一轮里新订阅了项目或应用了远端事务时按项目代码通知宿主，宿主转给手机快照的去抖（`DeskAdmin::on_change`）：初始事务不带事件，手机按全局流标脏看不到（R1-13）。带机器段的编号符合手机的 `TASK_KEY_PATTERN`；改号的 `~` 写法手机不认                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | WI-13                                       |
| §2.8 文档键、§6.10 上传与读取                  | 键只有名册、设备、代码占位、项目与知识库的那几类                                                                                                                    | **密钥库上云（ATM-D-797）**：机器空间另有 `<D>/v/<V>/<vrev>`（不可变对象，CAS 0，信封 v2 同样用空间密钥）：密钥库条目的一个版本，里面的值再用由空间密钥派生的库同步钥加密一层。它不经事务流、发件表、收件表与事件；每一轮在项目的上传、拉取、应用之后由 `sync/src/desk_vault.rs` 处理，写、删经 `outbound`。格式与规则见[密钥库规格](./secrets-vault.md) §12                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            | ATM-D-797                                   |
| §5.7、§5.10、§5.12、§6.8、§6.15、§8.5          | 检查点清单、检查点分区、换钥（B 对象）的格式、判断与向量                                                                                                            | **现在没有代码**：双机同步从没用到，已删去编解码、只有它们用的常量（`MUTABLE_SOFT_PLAINTEXT`、`PARTITION_TARGET_BYTES`、`PARTITION_MAX_PREFIX`、`B_MAX_REFS`）、三个错误码、参考模型的 `coverage` 模块与两个向量文件（`coverage.json`、`b_size.json`）。正文保留为设计；要做时从提交 `334a141c`（引入）与 `1943d168`（评审修订，最后版本）找回，参考模型那部分在 `af7d0d7d`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | ATM-T-1379                                  |
