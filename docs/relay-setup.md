# 中继服务器配置指南

ATM 的手机同步和多台电脑同步（[ADR-019](adr/ADR-019-cross-device-sync.md)）都经一个**你自己部署的中继** `atm-relay` 交换加密过的数据。本文是部署它的标准步骤，写成 Agent 可以照着逐步执行、逐步核对的形式。中继的接口、限额与兼容性细节见 [apps/relay/README.md](../apps/relay/README.md)，手机那一侧见[手机端部署](mobile-deploy.md)。

> 状态：初版（2026-12-10，ATM-T-1245）。中继部分按 `atm-relay` 1.0 的现有功能写，今天就能照做；「在 ATM 里填写」中多台电脑的部分要等 ADR-019 实现后才有界面，届时随 WI-14 定稿。

## 0. 先选：自建还是 AyanamiCloud

| 方式             | 适合谁                 | 说明                                                                                                                                                                                                                                                       |
| ---------------- | ---------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 自建 `atm-relay` | 所有人                 | 本文第 1～9 节                                                                                                                                                                                                                                             |
| AyanamiCloud     | 维护者本人（私有服务） | 在 AyanamiCloud 网页「应用」里登记一个 app（多台电脑建议 `atm-desk`，手机 `atm`），各签一枚 token，然后直接跳到第 5 节。它没有长轮询，电脑每 4 秒轮询一次。**它能否承担每空间 500 MB 的常驻存储还没有实测**（ADR-019 WI-14），实测前大量数据建议用自建中继 |

中继**只看得到密文**、键名、大小和时间，读不到任务内容。但从多台电脑同步开始，它保存的是全部同步数据（ADR-019 决定 3），**要像数据库一样备份**（第 6 节）。

## 1. 需要准备什么

开始前向用户确认这几项，缺一项就停下来问，不要猜：

| 项目     | 要求                                                                                                  | 例子                      |
| -------- | ----------------------------------------------------------------------------------------------------- | ------------------------- |
| 服务器   | Linux，能装 Docker（含 `docker compose` v2）；电脑和手机都能访问到它；磁盘 ≥ 应用数 × 配额 × 2 + 备份 | 云服务器、NAS、常开的电脑 |
| 域名     | 一个已解析到服务器公网 IP 的域名（A / AAAA 记录）                                                     | `relay.example.com`       |
| 端口     | 服务器的 80、443 对外开放（Caddy 申请证书要用 80）                                                    | —                         |
| 部署目录 | 放 compose 文件、备份的目录                                                                           | `/opt/atm-relay`          |
| 配额     | 每个同步空间的字节上限，默认 500 MB                                                                   | `524288000`               |

下文所有 `relay.example.com` 换成用户的域名，`/opt/atm-relay` 换成部署目录。

前提检查（每条都要成功）：

```bash
docker version --format '{{.Server.Version}}'        # 有输出即可
docker compose version                               # v2.x
docker buildx version                                # 构建要用 BuildKit
getent hosts relay.example.com                       # 解析出的 IP 应是本机公网 IP
```

## 2. 取源码、写配置

```bash
sudo mkdir -p /opt/atm-relay && sudo chown "$USER" /opt/atm-relay
cd /opt/atm-relay
git clone https://github.com/ayanamislover/AyanamiTaskManager.git
mkdir -p backups
```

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
- 其余限额（请求体 300 KiB、每 token 50 次/秒、变更保留 30 天或 1 万条等）保持默认即可，全部列在 [apps/relay/README.md「限额」](../apps/relay/README.md#限额)。变更流过期只会让客户端重新列一遍文档，不丢数据。

## 3. 构建并启动

```bash
cd /opt/atm-relay
docker compose build relay
docker compose up -d
docker compose ps                                     # relay、caddy 都是 running；relay 稍后变 healthy
docker compose exec relay atm-relay --version         # 打印版本号
```

核对（证书申请可能要几十秒，失败就等一会儿再试一次）：

```bash
curl -fsS https://relay.example.com/health/live       # 期望输出 {"ok":true}
```

## 4. 建应用、签 token

第一次启动时中继自动建了手机用的 app `atm`，并把第一枚 token 写进 `/data/initial-token.txt`。

**多台电脑同步**用单独的 app（一个同步空间一个 app，配额才是「每空间」）：

```bash
docker compose exec relay atm-relay app create atm-desk --name 多台电脑同步
# 每台电脑一枚 token，标签写电脑名。stdout 只有 token 明文这一行，只出现这一次：
docker compose exec relay atm-relay token create --app atm-desk --label 台式机
docker compose exec relay atm-relay token create --app atm-desk --label 笔记本
```

**手机同步**（如果要用）：

```bash
docker compose exec relay cat /data/initial-token.txt   # app atm 的第一枚 token
```

无论用不用手机同步，抄完都删掉这个文件：

```bash
docker compose exec relay rm /data/initial-token.txt
```

把 token 交给用户，**不要写进任何文件、日志、提交或 ATM 记录**。每台电脑用自己的 token，丢了或换电脑时可以单独吊销（第 8 节）。

核对 token（`<TOKEN>` 换成刚签的那枚）：

```bash
curl -fsS -H "Authorization: Bearer <TOKEN>" https://relay.example.com/v1/apps/atm-desk
# 期望：JSON 里 "id":"atm-desk"，并且有 "relay":{"name":"atm-relay",…,"long_poll":true,…}
```

可选，对这台中继跑一遍兼容性契约测试（会在 `contract/<运行 ID>/` 前缀下读写并清理自己的文档，只对自己的中继跑）：

```bash
cd /opt/atm-relay/AyanamiTaskManager
RELAY_CONTRACT_URL=https://relay.example.com RELAY_CONTRACT_APP=atm-desk RELAY_CONTRACT_TOKEN=<TOKEN> \
  pnpm --filter @ayanami-task/relay contract
```

## 5. 在 ATM 里填写

- **手机同步**（现在可用）：桌面端「设置 → 手机同步」填服务器地址 `https://relay.example.com`、app `atm`、token，然后按[手机端部署](mobile-deploy.md)配对手机。
- **多台电脑同步**（ADR-019 实现后）：
  1. 在第一台电脑「设置 → 多台电脑」填地址、app `atm-desk`、这台电脑的 token，建立同步空间（这台成为 S0），勾选要同步的项目和范围。
  2. 点「生成配对码」，得到一段以 `atmd1:` 开头的文字。**它包含空间密钥，等于这个空间的全部权限**：只用自己的方式带到另一台电脑（远程桌面剪贴板、U 盘），不要发到聊天群或贴进 ATM 记录。
  3. 在另一台电脑「设置 → 多台电脑」粘贴配对码，把 token 换成这台电脑自己的，加入后勾选要订阅的项目。
  - 手机配对码以 `atm1:` 开头，电脑之间的以 `atmd1:` 开头，两者不能混用。

## 6. 备份

中继的全部数据在数据卷里的 `relay.db`（运行时另有 `-wal`、`-shm`）。用 SQLite 的 `VACUUM INTO` 在线做一致的快照，不用停机。

`/opt/atm-relay/backup.sh`：

```bash
#!/bin/sh
set -eu
cd /opt/atm-relay
stamp=$(date +%Y%m%d-%H%M)
docker compose exec -T relay rm -f /data/backup.db
docker compose exec -T relay node -e "
const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync('/data/relay.db');
db.exec(\"VACUUM INTO '/data/backup.db'\");
db.close();
const check = new DatabaseSync('/data/backup.db', { readOnly: true });
const r = check.prepare('PRAGMA integrity_check').get();
check.close();
if (Object.values(r)[0] !== 'ok') { console.error('integrity_check failed'); process.exit(1); }
"
docker compose cp relay:/data/backup.db "backups/relay-$stamp.db"
docker compose exec -T relay rm -f /data/backup.db
find backups -name 'relay-*.db' -mtime +30 -delete
echo "backup ok: backups/relay-$stamp.db"
```

```bash
chmod +x /opt/atm-relay/backup.sh
/opt/atm-relay/backup.sh                                 # 先手动跑一次，期望最后一行 backup ok
( crontab -l 2>/dev/null; echo "17 3 * * * /opt/atm-relay/backup.sh >> /opt/atm-relay/backups/backup.log 2>&1" ) | crontab -
```

- 每天 3:17 一份，保留 30 天。备份文件里是密文，但键名、大小与时间可见，放在只有自己能读的地方；最好再拷一份到另一台机器或对象存储。
- 备份期间数据卷里会临时多出一份库的大小，磁盘要留出余量。

## 7. 从备份恢复

```bash
cd /opt/atm-relay
docker compose stop relay
docker compose run --rm --no-deps --entrypoint sh -v "$PWD/backups:/backup:ro" relay \
  -c "rm -f /data/relay.db /data/relay.db-wal /data/relay.db-shm && cp /backup/relay-<时间戳>.db /data/relay.db"
docker compose start relay
curl -fsS https://relay.example.com/health/live           # {"ok":true}
```

恢复后不需要在电脑上做任何事：

- 客户端手里的游标比库里新，中继回 `410 CURSOR_EXPIRED`，客户端自动重新列文档。
- **多台电脑同步**：每台电脑核对自己上传过的数据是否还在，缺的从本机自动补传（ADR-019 §7.6）。恢复后让各台电脑都联网开一会儿 ATM。
- **手机同步**：电脑会重新发布快照；只有「手机发出、电脑还没收到」的命令会丢。

## 8. 升级、调整配额、吊销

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

回退：把 `compose.yaml` 的 `image` 改成 `atm-relay:previous`，按第 7 节恢复升级前的那份备份，再 `docker compose up -d relay`。

**查看用量、调整配额**：

```bash
docker compose exec relay atm-relay app list             # 每个 app 的文档数与字节数
# 改 relay.env 里的数值后重建容器生效：
docker compose up -d relay
```

用量到配额时中继回 `507 INSUFFICIENT_STORAGE`：ATM 停止上传、本机照常写，设置页提示「云端空间已满」。处理办法是调高 `ATM_RELAY_MAX_APP_BYTES`（磁盘允许的话），或在 ATM 里关掉「会话与时间线」、清理旧的历史版本、取消同步不需要的项目。

**吊销某台电脑或某部手机的 token**：

```bash
docker compose exec relay atm-relay token list --app atm-desk   # 按标签找到 tok_… ID
docker compose exec relay atm-relay token revoke tok_xxxxxxxxxxxxxxxx
```

吊销立即生效。但 token 只管「能不能连中继」，**不管「能不能解密」**：电脑丢失、配对码泄露时，还要在 ATM 里「撤销」那台电脑，让其余电脑换新的空间密钥（ADR-019 §9.5）。

## 9. 排障

| 现象                                    | 原因与处理                                                                              |
| --------------------------------------- | --------------------------------------------------------------------------------------- |
| `curl` 证书错误或连不上                 | 域名没解析到本机、80/443 没开放、Caddy 还在申请证书。`docker compose logs caddy` 看原因 |
| `401 UNAUTHORIZED`                      | token 写错或已吊销。重新签一枚                                                          |
| `403 FORBIDDEN`                         | token 属于别的 app（例如拿手机的 token 去访问 `atm-desk`）                              |
| `413 PAYLOAD_TOO_LARGE`                 | 单个请求超过 300 KiB。ATM 自己会分片到 160 KiB 以内，出现说明客户端版本不对，升级 ATM   |
| `429 RATE_LIMITED` / `TOO_MANY_WAITERS` | 同一枚 token 被多台设备共用或请求过快。每台电脑用自己的 token                           |
| `507 INSUFFICIENT_STORAGE`              | 到配额了，见第 8 节                                                                     |
| `410 CURSOR_EXPIRED`                    | 正常：设备离线太久或中继从备份恢复，客户端会自动重新同步                                |
| 中继起不来，日志说环境变量必须是正整数  | `relay.env` 里的值写错（例如 `500MB`），改成字节数                                      |
| 中继起不来，说库由更新版本创建          | 用旧镜像打开了升级过的库。换回新镜像，或按第 7 节恢复升级前的备份                       |

完成后向用户汇报：中继地址、建了哪些 app、给哪些电脑签了 token（只报标签和 `tok_` ID，不报明文）、配额、备份位置与计划任务。
