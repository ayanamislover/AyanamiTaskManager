# 中继服务器配置指南

ATM 的手机同步和多台电脑同步（[ADR-019](adr/ADR-019-cross-device-sync.md)）都经一个**你自己部署的中继** `atm-relay` 交换加密过的数据。本文是部署它的标准步骤，写成 Agent 可以照着逐步执行、逐步核对的形式。中继的接口、限额与兼容性细节见 [apps/relay/README.md](../apps/relay/README.md)，手机那一侧见[手机端部署](mobile-deploy.md)。

> 状态：初版（2026-12-10，ATM-T-1245）。中继部分按 `atm-relay` 1.0 的现有功能写，今天就能照做。
>
> **多台电脑同步现在是最小实现（ATM-D-796，2026-12-13 起）**，ATM 侧的操作照[多台电脑同步设置说明](multi-device-setup.md)做。它和本文写的目标设计有三处不同：①不另建 app `atm-desk`，和手机同步共用 app `atm` 与同一枚 token（第 4 节的 `atm-desk` 步骤现在用不上）；②云端满额时不会自动清理，只提示「云端存储已满」；③没有「撤销」某台电脑。

## 0. 先选：自建还是 AyanamiCloud

| 方式             | 适合谁                 | 说明                                                                                                                                                                                                                                           |
| ---------------- | ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 自建 `atm-relay` | 所有人                 | 本文第 1～9 节                                                                                                                                                                                                                                 |
| AyanamiCloud     | 维护者本人（私有服务） | 在 AyanamiCloud 网页「应用」里登记 app（多台电脑建议 `atm-desk`，手机 `atm`），各签 token，然后跳到第 5 节。它没有长轮询，电脑每 4 秒轮询一次。**它能否承担每空间 500 MB 的常驻存储还没有实测**（ADR-019 WI-14），实测前大量数据建议用自建中继 |

中继**只看得到密文**、键名、大小和时间，读不到任务内容。但从多台电脑同步开始，它保存的是全部同步数据（ADR-019 决定 3），**要像数据库一样备份**（第 6 节）。

## 1. 需要准备什么

开始前向用户确认这几项，缺一项就停下来问，不要猜：

| 项目     | 要求                                                                             | 例子                      |
| -------- | -------------------------------------------------------------------------------- | ------------------------- |
| 服务器   | Linux；电脑和手机都能访问到它；磁盘 ≥ 应用数 × 配额 × 2 + 30 天备份              | 云服务器、NAS、常开的电脑 |
| 软件     | Docker（含 `docker compose` v2 与 buildx）、`git`、`curl`、`flock`（util-linux） | —                         |
| 域名     | 已解析到服务器公网 IP 的域名（A / AAAA 记录）                                    | `relay.example.com`       |
| 端口     | 服务器的 80、443 对外开放（Caddy 申请证书要用 80）                               | —                         |
| 部署目录 | 放 compose 文件、脚本和备份的目录                                                | `/opt/atm-relay`          |
| 配额     | 每个同步空间的字节上限，默认 500 MB                                              | `524288000`               |

下文所有 `relay.example.com` 换成用户的域名，`/opt/atm-relay` 换成部署目录。

前提检查（每条都要成功）：

```bash
docker version --format '{{.Server.Version}}'        # 有输出即可
docker compose version                               # v2.x
docker buildx version                                # 构建要用 BuildKit
git --version && curl --version | head -1 && flock --version
getent hosts relay.example.com                       # 解析出的 IP 应是本机公网 IP
```

**token 的处理规则**（全文适用）：token 只在终端里出现，**不写进任何文件、命令行参数、日志、提交或 ATM 记录**。需要在命令里用时，先 `read -rs TOKEN` 粘贴（不回显、不进 shell 历史），用完 `unset TOKEN`。

## 2. 取源码、写配置

```bash
sudo mkdir -p /opt/atm-relay && sudo chown "$USER" /opt/atm-relay
cd /opt/atm-relay
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
mkdir -m 700 backups
touch revoked-tokens.txt && chmod 600 revoked-tokens.txt
```

`revoked-tokens.txt` 记下每一次吊销的 token ID（第 8 节），从备份恢复后要据此重新吊销。

写三个文件。

`/opt/atm-relay/compose.yaml`：

```yaml
name: atm-relay
services:
  relay:
    image: atm-relay:current
    build:
      context: ./AyanamiTaskManager
      dockerfile: apps/relay/Dockerfile
    # 放在 Caddy 后面：只在 compose 内网监听，并信任代理转发的来源地址（只用于未认证请求的限流）
    command: ["serve", "--listen", "0.0.0.0:8790", "--trust-proxy"]
    env_file: relay.env
    volumes:
      - relay-data:/data
    expose: ["8790"]
    restart: unless-stopped
  caddy:
    image: caddy:2
    ports: ["80:80", "443:443"]
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
      - caddy-config:/config
    depends_on: [relay]
    restart: unless-stopped
volumes:
  relay-data:
  caddy-data:
  caddy-config:
```

`/opt/atm-relay/Caddyfile`（Caddy 自动申请并续期证书）：

```caddyfile
relay.example.com {
	reverse_proxy relay:8790
}
```

`/opt/atm-relay/relay.env`（限额，全部是正整数，写错中继会拒绝启动）：

```bash
# 每个 app 的总字节上限：一个同步空间占一个 app，所以这就是「每空间配额」。500 MB：
ATM_RELAY_MAX_APP_BYTES=524288000
# 每个 app 的文档数上限。多台电脑同步按项目分块存放，默认的 5000 不够，调到 50000：
ATM_RELAY_MAX_DOCUMENTS=50000
```

说明：

- 这两个值对这台中继上**所有** app 生效（手机用的 `atm` 也是）。按 app 单独设置要等 `atm-relay` 支持（ADR-019 WI-14）。
- 其余限额保持默认，全部列在 [apps/relay/README.md「限额」](../apps/relay/README.md#限额)。变更流过期只会让客户端重新列一遍文档，不丢数据。

## 3. 构建并启动

```bash
cd /opt/atm-relay
docker compose build relay
docker compose up -d
docker compose ps                                     # relay、caddy 都是 running；relay 稍后变 healthy
docker compose exec relay atm-relay --version         # 打印版本号
curl -fsS https://relay.example.com/health/live       # 期望 {"ok":true}；证书申请要几十秒，失败就等一会儿再试
```

## 4. 建应用、签 token

第一次启动时中继自动建了手机用的 app `atm`，并把第一枚 token 写进 `/data/initial-token.txt`。

**多台电脑同步**用单独的 app（一个同步空间一个 app，配额才是「每空间」）：

```bash
docker compose exec relay atm-relay app create atm-desk --name 多台电脑同步
# 每台电脑一枚 token，标签写电脑名。输出只有 token 明文这一行，只出现这一次，直接交给用户：
docker compose exec relay atm-relay token create --app atm-desk --label 台式机
docker compose exec relay atm-relay token create --app atm-desk --label 笔记本
```

**手机同步**（如果要用）：`docker compose exec relay cat /data/initial-token.txt` 得到 app `atm` 的第一枚 token。

无论用不用手机同步，都删掉这个文件：

```bash
docker compose exec relay rm /data/initial-token.txt
```

核对 token（粘贴刚签的那枚）：

```bash
read -rs TOKEN
printf 'Authorization: Bearer %s\n' "$TOKEN" | curl -fsS -H @- https://relay.example.com/v1/apps/atm-desk
unset TOKEN
# 期望：JSON 里 "id":"atm-desk"，并且有 "relay":{"name":"atm-relay",…,"long_poll":true,…}
```

可选：对这台中继跑兼容性契约测试。它在宿主机上运行，额外需要 Node.js ≥ 22.13、pnpm，并在仓库里先 `pnpm install`；会在 `contract/<运行 ID>/` 前缀下读写并清理自己的文档，只对自己的中继跑：

```bash
cd /opt/atm-relay/AyanamiTaskManager && pnpm install --frozen-lockfile
read -rs TOKEN
RELAY_CONTRACT_URL=https://relay.example.com RELAY_CONTRACT_APP=atm-desk RELAY_CONTRACT_TOKEN="$TOKEN" \
  pnpm --filter @ayanami-task/relay contract
unset TOKEN
```

## 5. 在 ATM 里填写

- **手机同步**（现在可用）：桌面端「设置 → 手机同步」填地址 `https://relay.example.com`、app `atm`、token，然后按[手机端部署](mobile-deploy.md)配对手机。
- **多台电脑同步**：现在照 [multi-device-setup.md](multi-device-setup.md) 操作。下面是目标设计的步骤，留作参考：
  1. 在第一台电脑「设置 → 多台电脑」填地址、app `atm-desk`、这台电脑的 token、配额（默认 500 MB，与 `relay.env` 一致），建立同步空间（这台成为 S0），勾选项目和范围。
  2. 点「生成配对码」，得到以 `atmd1:` 开头的文字。**它包含空间密钥，等于这个空间的全部权限**：只用自己的方式带到另一台电脑（远程桌面剪贴板、U 盘），不要发到聊天群或贴进 ATM 记录。
  3. 在另一台电脑粘贴配对码，把 token 换成这台电脑自己的，加入后勾选要订阅的项目。
  - 手机配对码以 `atm1:` 开头，电脑之间的以 `atmd1:` 开头，两者不能混用。

## 6. 备份

数据在数据卷里的 `relay.db`（运行时另有 `-wal`、`-shm`）。用 SQLite 的 `VACUUM INTO` 在线做一致快照，不停机。

`/opt/atm-relay/backup.sh`：

```bash
#!/bin/sh
set -eu
cd /opt/atm-relay
exec 9>backups/.lock
flock -n 9 || { echo "另一个备份正在进行" >&2; exit 1; }
umask 077
stamp=$(date +%Y%m%d-%H%M%S)
tmp="/data/backup-$stamp.db"
docker compose exec -T -e TMP="$tmp" relay node -e "
const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync('/data/relay.db');
db.exec(\"VACUUM INTO '\" + process.env.TMP + \"'\");
db.close();
const check = new DatabaseSync(process.env.TMP, { readOnly: true });
const ok = Object.values(check.prepare('PRAGMA integrity_check').get())[0] === 'ok';
check.close();
if (!ok) { console.error('integrity_check failed'); process.exit(1); }
"
docker compose cp "relay:$tmp" "backups/relay-$stamp.db"
docker compose exec -T relay rm -f "$tmp"
find backups -name 'relay-*.db' -mtime +30 -delete
echo "backup ok: backups/relay-$stamp.db"
```

```bash
chmod 700 /opt/atm-relay/backup.sh
/opt/atm-relay/backup.sh                                 # 先手动跑一次，期望最后一行 backup ok
( crontab -l 2>/dev/null; echo "17 3 * * * /opt/atm-relay/backup.sh >> /opt/atm-relay/backups/backup.log 2>&1" ) | crontab -
```

- 每天一份，**保留 30 天**（与 ATM 本机保留自有数据的时长对齐，见第 7 节）。`flock` 防止两个备份同时跑，文件名精确到秒，目录只有自己能读。
- 备份里只有密文、token 的哈希和键名，没有解密密钥，但仍放在只有自己能读的地方；最好再拷一份到另一台机器或对象存储。
- 备份期间数据卷会临时多出一份库的大小。

## 7. 从备份恢复

恢复分三步，**每一步成功才做下一步，任何一步失败外部服务都保持关闭**：

1. `restore.sh`：停掉 Caddy 与中继，校验备份，留下当前库，原子替换。**不启动任何服务**。
2. 用**目标镜像**重建中继容器（正常恢复用当前镜像；回退升级时先把镜像改回旧版，见第 8 节）。
3. `reconcile-tokens.sh`：按 `revoked-tokens.txt` 重新吊销、逐个复核，全部确认后才启动 Caddy。

`/opt/atm-relay/restore.sh`：

```bash
#!/bin/sh
# 用法：./restore.sh relay-20261210-031700.db
set -eu
cd /opt/atm-relay
exec 9>backups/.lock                                    # 与 backup.sh 同一把锁，恢复和备份不会同时进行
flock -n 9 || { echo "备份或恢复正在进行" >&2; exit 1; }
file=$(basename "$1")
[ -s "backups/$file" ] || { echo "找不到备份 backups/$file" >&2; exit 1; }
stamp=$(date +%Y%m%d-%H%M%S)
docker compose stop caddy relay                         # 先停对外服务，再停中继
# 备份由宿主机读出、经标准输入送进容器，不要求容器用户能读宿主机的 backups 目录
docker compose run --rm --no-deps -T --entrypoint sh relay -c 'cat > /data/relay.db.new' < "backups/$file"
docker compose run --rm --no-deps -T --entrypoint sh -e STAMP="$stamp" relay -s <<'EOS'
set -eu
node -e "
const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync('/data/relay.db.new', { readOnly: true });
const ok = Object.values(db.prepare('PRAGMA integrity_check').get())[0] === 'ok';
const apps = db.prepare('SELECT count(*) AS n FROM apps').get().n;
db.close();
if (!ok || apps < 1) { console.error('不是完整的 atm-relay 库'); process.exit(1); }
"
mkdir "/data/pre-restore-$STAMP"                        # 当前库连同 -wal/-shm 原样留一份
for f in /data/relay.db /data/relay.db-wal /data/relay.db-shm; do
  if [ -e "$f" ]; then cp -p "$f" "/data/pre-restore-$STAMP/"; fi
done
rm -f /data/relay.db-wal /data/relay.db-shm             # 原子替换
mv /data/relay.db.new /data/relay.db
echo "restored; previous database kept in /data/pre-restore-$STAMP"
EOS
echo "数据已替换。下一步：docker compose up -d --force-recreate relay，然后 ./reconcile-tokens.sh"
```

`/opt/atm-relay/reconcile-tokens.sh`：

```bash
#!/bin/sh
# 恢复后重新吊销 revoked-tokens.txt 里的 token，逐个复核；全部确认后才开放 HTTPS。
set -eu
cd /opt/atm-relay
# 入口检查：先单独取服务状态，查询失败就退出（不能当成「Caddy 没运行」）
running=$(docker compose ps --status running --services) || { echo "无法查询服务状态" >&2; exit 1; }
case " $(echo $running) " in
  *" caddy "*) echo "Caddy 正在运行：先完成恢复流程再执行本脚本" >&2; exit 1 ;;
esac
# 文件缺失或读不出来直接失败；只有成功读到的空文件才表示没有吊销记录。原文直接交给 node 拆分，不经 shell 管道
[ -f revoked-tokens.txt ] && [ -r revoked-tokens.txt ] || { echo "读不到 revoked-tokens.txt" >&2; exit 1; }
raw=$(cat revoked-tokens.txt) || { echo "读取 revoked-tokens.txt 失败" >&2; exit 1; }
docker compose exec -T -e IDS="$raw" relay node -e "
const { execFileSync } = require('node:child_process');
const list = () => JSON.parse(execFileSync('atm-relay', ['token', 'list', '--json'], { encoding: 'utf8' }));
const ids = (process.env.IDS || '').split(/\s+/).filter(Boolean);
for (const id of ids) {
  const t = list().find((x) => x.id === id);
  if (!t) { console.log(id + '：恢复出的库里没有（备份之后才签发），无需吊销'); continue; }
  if (t.revoked_at) { console.log(id + '：已吊销'); continue; }
  execFileSync('atm-relay', ['token', 'revoke', id], { stdio: 'inherit' });   // 失败即抛错退出
}
const still = list().filter((t) => ids.includes(t.id) && !t.revoked_at);
if (still.length) { console.error('仍然有效：' + still.map((t) => t.id).join(' ')); process.exit(1); }
console.log('吊销已全部复核');
" </dev/null
docker compose exec -T relay atm-relay app list </dev/null     # 文档数、字节数应与恢复点相符
docker compose start caddy
echo "已开放 HTTPS"
```

```bash
chmod 700 /opt/atm-relay/restore.sh /opt/atm-relay/reconcile-tokens.sh
ls /opt/atm-relay/backups                               # 选一份
/opt/atm-relay/restore.sh relay-20261210-031700.db
docker compose up -d --force-recreate relay
/opt/atm-relay/reconcile-tokens.sh
curl -fsS https://relay.example.com/health/live
```

- `restore.sh` 在替换之前失败，原库都没有被动过：找不到备份文件时脚本在停服务之前就退出，原服务状态不变；校验不过时 Caddy 与中继已经停下，换一份备份重来，或 `docker compose start relay caddy` 恢复原状。替换之后若要退回，把 `/data/pre-restore-<时间>/` 里的文件按同样方式换回。
- `reconcile-tokens.sh` 的入口检查（查询服务状态失败、或 Caddy 正在运行）不通过时，脚本直接退出、不改变任何服务状态；入口检查通过（已确认 Caddy 停着）之后的任何失败，**Caddy 都保持关闭**：看报错（容器没起来、库被锁、某个 token 吊销失败），处理后重跑，直到输出「吊销已全部复核」。
- **备份之后才签发的 token 已不存在**，用它们的电脑和手机会收到 401，需要重新签发并在 ATM 里换上。
- 恢复确认无误、运行几天后，删掉 `/data/pre-restore-<时间>/` 释放空间。

恢复之后客户端会发生什么（不需要在电脑上操作，但要让各台电脑联网开一会儿 ATM）：

- 客户端的游标比库里新，中继回 `410`，客户端重新列文档；ATM 另外每天自查一次，不只靠 410。
- **多台电脑同步**：每台电脑把云端缺的自有数据补传上去。恢复点在 **30 天以内**时不丢当前数据；更旧的恢复点，各电脑会以本地状态重新发布，当前数据仍完整，但更早的中间版本与时间线明细可能缺失（ADR-019 §7.6）。
- **手机同步**：电脑重新发布快照；恢复点之后手机发出、电脑还没收到的命令，以及恢复点之后的命令回执会丢。

## 8. 升级、配额、吊销

**升级**（新版第一次打开旧库会迁移结构，之后旧版拒绝打开，所以先备份、保留旧镜像）：

```bash
cd /opt/atm-relay
./backup.sh
docker tag atm-relay:current atm-relay:previous
git -C AyanamiTaskManager pull --ff-only
docker compose build relay
docker compose up -d relay
docker compose exec relay atm-relay --version
curl -fsS https://relay.example.com/health/live
```

回退（顺序不能换，否则新版容器会先把恢复出的旧库再迁移一次）：① 把 `compose.yaml` 的 `image` 改成 `atm-relay:previous`；② `./restore.sh <升级前的那份备份>`（只替换数据，不启动任何服务）；③ `docker compose up -d --force-recreate relay`，此时用的已是旧镜像；④ `./reconcile-tokens.sh`，确认后才开放 HTTPS。

**用量与配额**：

```bash
docker compose exec relay atm-relay app list             # 每个 app 的文档数与字节数
# 改 relay.env 后重建容器生效：
docker compose up -d --force-recreate relay
```

（目标设计，最小实现里还没有：现在 `507` 只提示「云端存储已满」，要调高上限，见 [multi-device-setup.md](multi-device-setup.md) 第 1 节。）多台电脑同步接近配额时，ATM **自动从最旧的开始清理**云端历史（时间线、被覆盖的旧版本、已合并的日志），上传不停，各台电脑会看到一条「已自动清理某日期之前的历史」的提示；各电脑本地的历史不受影响（ADR-019 §7.5）。两种情况需要人处理，ATM 会分别提示：**当前数据本身**超过配额（调高 `ATM_RELAY_MAX_APP_BYTES`，或在 ATM 里取消同步某些项目、从云端删除不用的项目）；**云端维护空间不足**（剩余空间放不下清理时要重写的一个分区，约 6 MiB 与 50 个文档，同样靠调高配额解决）。中继的 507 本身分不出这两种原因，以 ATM 设置页的提示为准。

**吊销某台电脑或某部手机的 token**：

```bash
docker compose exec relay atm-relay token list --app atm-desk   # 按标签找到 tok_… ID
docker compose exec relay atm-relay token revoke tok_xxxxxxxxxxxxxxxx
echo tok_xxxxxxxxxxxxxxxx >> /opt/atm-relay/revoked-tokens.txt   # 恢复备份后要据此重新吊销
```

吊销立即生效。但 token 只管「能不能连中继」，**不管「能不能解密」**：电脑丢失、配对码泄露时，还要在 ATM 里「撤销」那台电脑，让其余电脑换新的空间密钥（ADR-019 §9.5；最小实现里还没有撤销，见 [multi-device-setup.md](multi-device-setup.md) 第 8 节）。

## 9. 排障

| 现象                                           | 原因与处理                                                                                                         |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `curl` 证书错误或连不上                        | 域名没解析到本机、80/443 没开放、Caddy 还在申请证书。`docker compose logs caddy` 看原因                            |
| `401 UNAUTHORIZED`                             | token 写错、已吊销，或中继从备份恢复后不存在了。重新签一枚                                                         |
| `403 FORBIDDEN`                                | token 属于别的 app（例如拿手机的 token 去访问 `atm-desk`）                                                         |
| `413 PAYLOAD_TOO_LARGE`                        | 单个请求超过 300 KiB。ATM 自己会分片，出现说明客户端版本不对，升级 ATM                                             |
| `429 RATE_LIMITED` / `TOO_MANY_WAITERS`        | 同一枚 token 被多台设备共用或请求过快。每台电脑用自己的 token                                                      |
| `507 INSUFFICIENT_STORAGE`                     | 到配额了。ATM 会自动清理旧历史后重试；持续出现时看 ATM 设置页是「当前数据超过配额」还是「维护空间不足」，见第 8 节 |
| `410 CURSOR_EXPIRED`                           | 正常：设备离线太久或中继从备份恢复，客户端会自动重新同步                                                           |
| 中继起不来，说环境变量必须是正整数             | `relay.env` 里的值写错（例如 `500MB`），改成字节数                                                                 |
| 中继起不来，说库由更新版本创建                 | 用旧镜像打开了升级过的库。换回新镜像，或按第 7 节恢复升级前的备份                                                  |
| `restore.sh` 报「不是完整的 atm-relay 库」     | 选错文件或备份损坏，原库没有被动过；换一份备份                                                                     |
| `reconcile-tokens.sh` 报「仍然有效」或吊销失败 | Caddy 保持关闭；处理报错后重跑，直到输出「吊销已全部复核」                                                         |

完成后向用户汇报：中继地址、建了哪些 app、给哪些电脑签了 token（只报标签和 `tok_` ID，不报明文）、配额、备份位置与计划任务、恢复脚本位置。
