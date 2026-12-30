# ADR-010：不复制 Hub 通信与评审职责

状态：Accepted

TaskManager 只管理目标、任务、进度、阻塞、决策、证据和 Agent session。消息投递、可信用户指令、终端、写入冲突、代码评审 bundle 与工作树继续由 CrossAgent Hub 负责，避免两个产品产生互相冲突的权限与真相。

例外：任务交给另一台电脑时，没提交、没推送的代码随任务带过去，ATM 只写 git 对象和 `refs/atm/*`，不动分支、索引与工作树，见 [ADR-021](./ADR-021-cross-device-lan-mac.md) 第 4 节。
