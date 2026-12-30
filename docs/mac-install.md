# 在 Mac 上安装

需要 Apple 芯片（M 系列）和 macOS 13 或更新的版本。

## 安装

打开「终端」，运行：

```bash
curl -fsSL https://github.com/ayanamislover/AyanamiTaskManager/releases/latest/download/install-mac.sh | bash
```

装完窗口自动打开，不用 `sudo`。程序在「应用程序」里（那里写不了时在 `~/Applications`），登录时自动在后台启动，终端里可以直接用 `atm`。

请用这条命令，不要用浏览器下载安装包：ATM 没有 Apple 的付费签名，浏览器下载的会被系统拦下。

## 日常使用

- 关掉窗口后 ATM 留在屏幕右上角的菜单栏里，服务照常。点图标可以重新打开或退出。
- 第一次打开时，系统问要不要允许 AyanamiTaskManager 的通知，点「允许」：Agent 等你回复时会弹出来，点它就打开那个任务。菜单栏图标旁的数字是正在等你的任务数。
- 连接 Agent：「设置 → Agent 接入」，点一下对应的客户端。
- 不想登录时启动：「设置」里关掉「登录时启动」。

## 连接 Windows 电脑

1. 在 Mac 上打开「设置 → 多台电脑」，选「让另一台电脑连到这台」。
2. 系统问「要允许 AyanamiTaskManager 接受传入网络连接吗」时点「允许」。点错了：「系统设置 → 网络 → 防火墙 → 选项」里改。
3. 在 Windows 上填 Mac 显示的地址和码。

其余见[多台电脑同步设置说明](multi-device-setup.md#局域网直连)。两台必须是同一版 ATM。

## 不让 Mac 睡着

Mac 睡着时另一台连不上它，修改先留在那台，Mac 醒来后自动补上。要它一直在（各版本系统的叫法略有不同，找不到就在「系统设置」里搜「睡眠」）：

- 台式机：「系统设置 → 能耗」，打开「显示器关闭时，防止自动进入睡眠」。
- 笔记本：接着电源，「系统设置 → 电池 → 选项」，打开「使用电源适配器供电且显示器关闭时，防止自动进入睡眠」。合上盖子仍会睡着。

## 更新

再运行一次安装的命令。数据不动，「登录时启动」保持你设的样子。Mac 版不会自己更新；Windows 那台升级后，这台也要升。

## 卸载

先在「设置 → Agent 接入」里卸载接入过的客户端，再运行：

```bash
curl -fsSL https://github.com/ayanamislover/AyanamiTaskManager/releases/latest/download/install-mac.sh | bash -s -- --uninstall
```

数据留着，再装回来还在。

## 数据在哪

都在 `~/Library/Application Support` 下：

| 文件夹                | 内容                                                                |
| --------------------- | ------------------------------------------------------------------- |
| `AyanamiTaskManager3` | 你的数据：任务、知识库、备份、设置，日志在它的 `logs` 里            |
| `AyanamiTaskManager`  | 给 Agent 看的说明书、文档和 Skills，由 ATM 自动更新，删了会重新生成 |

备份、恢复与 Windows 上相同，见[备份与恢复](backup-recovery.md)。

## Mac 版没有的

手机同步、把任务派给 Claude 自动执行、密钥库、应用内更新。
