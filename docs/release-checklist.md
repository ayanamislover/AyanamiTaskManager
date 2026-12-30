# 发布清单

本清单只保存稳定发布规则、证据入口和已知非阻塞项。测试数量、性能实测、提交、
候选 fingerprint、产物大小与哈希均由 `scripts/assemble-release.ts` 从本轮原始报告生成，
不得手填到这里，也不得沿用上一候选的结果。

## 证据层

发布证据只能按以下顺序单调推进：

1. `SOURCE_DONE`：源码与文档实现完成，完整源码 fingerprint 已冻结；
2. `CI_VERIFIED`：同一 fingerprint 的 CI 或明确标注的本地 CI 等价门禁通过；
3. `PACKAGED_VERIFIED`：同一候选 Setup 的 packaged 与 portable 验收通过；
4. `INSTALLED_VERIFIED`：同一候选 Setup 的安装、运行、重启、数据连续性和卸载验收通过。

不得跳级。任一层的 fingerprint、Git HEAD、source/lockfile hash、stage hash 或 Setup
字节身份不一致时，后续层必须拒绝推进。`SOURCE_DONE` 不能写成发布完成；本地 CI 等价证据
也不能冒充 GitHub Actions 运行记录。

## 稳定签发规则

- 输入必须是可由声明 HEAD 直接检出的干净工作树；发布校验后源码变化即作废。
- `--resume` 只允许完整 fingerprint 一致时复用，不能用局部 stage hash 绕过稳定签发门禁。
- CI 门禁覆盖格式、lint、类型、单元/集成、构建；Windows 发布验证覆盖 E2E、
  原生打包（package）、packaged、portable、distribution 与 installed smoke，以及安装演练（install-drill）、
  资源预算（budget）和掉电演练（power-loss）。
- packaged 与 installed 层必须读取逐项报告；顶层布尔值不能替代逐项检查。
- Setup 和 portable ZIP 都进入发布 manifest 与 checksum 文件；installed receipt 必须绑定
  实际安装的 Setup 身份和运行实例自报版本。
- 正式安装验收必须从真实 `%LOCALAPPDATA%` 运行；不得使用只对单个 Agent 可见的覆盖层。
- 发布前处理占用安装目录的桌面实例与 MCP stdio bridge；不得结束无关进程。
- 用户数据目录不属于卸载产物，安装、升级和卸载均不得误删。
- 版本目录带 `LICENSE` 与 `THIRD_PARTY_NOTICES.txt`（链接进原生程序的 crate、renderer bundle 里
  实际打进去的 npm 包；3.0 不再随包带 Node）。有组件既没有许可文本、又补不上标准 MIT 时声明里留
  `LICENSE_TEXT_PENDING`，assemble-release 拒绝组装候选。
- `--resume` 的证据同时绑定 `release/` 与 `output/package/` 两份制品；重新打包即作废。

## 执行入口

完整本地发布与安装验收分两步。装机前会核对这个提交在 GitHub 上的 `verify`，而升版提交是第一步现建的：

```powershell
pnpm exec tsx scripts/release-and-install.ts --version <target-version> --skip-install
# 推送、开 PR，等 verify 变绿
pnpm exec tsx scripts/release-and-install.ts --resume
```

`verify` 没有记录、没跑完或最近一次不是 success 时不安装；离线或确有必要时加 `--allow-red-ci`。
底层入口仍是 `pnpm release -- --full`；稳定签发不得依靠局部复用。独立 Windows workflow 的原始报告与制品必须上传，供 GitHub 侧复核。

### Mac 版

Mac 包不在 Windows 上做：每次 CI 的 `mac-app` job 都在 Apple 芯片的 Mac 上打包，再用安装脚本装上、
从头用到卸载（`scripts/mac-smoke.ts`），产物与截图是这次运行的 artifact `mac`。发布的就是升版提交那次 `verify`
验过的那一份，不另外构建：

```powershell
# <run>：升版提交在 GitHub 上那次 ci 运行的编号
gh run download <run> --name mac --dir output/mac-release
gh release upload v<版本> (Get-ChildItem output/mac-release/package-mac/atm-*, output/mac-release/package-mac/install-mac.sh)
```

先发布 Windows 版，再上传这三个文件（安装包、它的 `.sha256`、`install-mac.sh`）：发布脚本只认 Windows 的产物，
草稿里多出文件会停下。上传前看一眼 artifact 里的截图。用户的安装命令取最新一个 release 里的 `install-mac.sh`，
所以每个版本都要传，漏了它就报 404。

## 证据入口

- `release/test-report/summary.json`：候选身份、最高证据层、逐层来源与原始证据哈希；
- `release/test-report/summary.md`：从同一数据动态生成的人类可读报告；
- `release/test-report/release-verification.json` 与 `logs/`：源码/CI 等价门禁；
- `release/test-report/*-smoke-report.json`：packaged、portable、installed、distribution 逐项验收；
- `release/release.json`、`release/SHA256SUMS.txt`：候选与制品身份；
- `output/release-and-install.json`：最终当前安装实例回执；
- GitHub Actions 的 Windows release-validation run 与上传 artifact：远程 CI 证据。

## 非阻塞项

| 条目 | 说明 | 证据入口 |
| ---- | ---- | -------- |

空表表示当前没有已知非阻塞项；这不代表候选已经通过任何证据层。发现缺口时在表内登记，
并由生成报告原样带入。阻塞项不得降级写入本表。

## 历史说明

旧候选的手填验收数字和哈希仅保留在 Git 历史及其不可变发布制品中。它们不得出现在当前
动态清单，也不得被新候选的 assembler 读取为当前证据。
