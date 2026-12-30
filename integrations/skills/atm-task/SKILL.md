---
name: atm-task
description: 领取并完成一个 ATM READY 叶子 WorkItem，在有意义节点保存进度、证据与交接。
metadata:
  atm-integration-version: 8
---

# ATM Task

本 Skill 只执行一个具体叶子 WorkItem。

1. **先收旧账**：brief 的 `stale` 是停在进行中、却没人在做的任务（`mine: true` 是你这个 agent_id 留下的，已排进 `next` 最前）。开新任务前先逐条给去向：还要做就 `start` 接手；其实做完了就带证据 `complete`，要人验就 `verify`；不做了就 `release` 退回 READY，或 `cancel` 写明原因。条目带 `takeover: true` 的还挂着别人已过期的领取：`start`、`release` 等写入都要带上条目里的 `version` 作 `expected_version`，并加 `takeover_stale: true`；`takeover: false` 的没有领取，`next` 里列出的直接 `start` 即可。带 `on` 的在另一台电脑上，也许还在做：用户没说要在这台接着做就别动。看不出做没做完时先 `atm_task_get` 读最后进度与证据。
2. 没有对得上的任务就先 `atm_task_create` 建一个再做。从 brief 或 `atm_task_list`（`status: "open"`；只看自己领取的用 `mine: true`）找到 READY leaf；需要完整上下文时才 `atm_task_get`。`atm_task_patch(task_key, operation: "start")`：`start` 就是领取并开工。`claim` 只用于先占住、晚点再开工。
3. 执行实现；仅在阶段完成、显著变化、阻塞或关键证据出现时写 `atm_progress_add`。`summary` 写清做到哪、下一步是什么：上下文压缩后 `atm_brief` 的 `recentProgress` 给回最近一条，更早的用 `atm_task_get(last_progress: N)`，不用另记一份文件。
4. 长期事实、决策、风险和参考写 `atm_record`。
5. 工作中发现独立事项时创建新 WorkItem，并传 `discovered_from`（已有任务 key，或同批的 `client_ref` / 序号）记录来源；不要把它误写成阻塞依赖，也不要顺手扩大范围。
6. 如果当前任务实际过大，停止继续塞入同一任务，回到 `atm-plan` 拆分剩余工作。
7. 按 acceptance 与 checklist 验收后，一次 `complete`（可同时带 `evidence`、`checklist`）或 `verify_and_complete`，不要为形式拆成多次往返；仍由完成闸门检查证据。需要单独等待验收时才分别 `verify`、`complete`。任务带「独立复核通过」检查项时，不要自己勾掉它，按 `atm-review` 发起复核。
8. 整段对话收工时调用 `atm_end`，做完一个任务或答完一轮不用。结束前手上每个任务都要有去向：做完的 `complete`；没做完就 `atm_end(outcome: "paused")`，会给每个写交接，下一个会话从 brief 的 `stale` 接回；卡住的用 `block` 写明原因；在等的按下面放好。说 `completed` 却还攥着在做的任务会被 `UNFINISHED_CLAIMS` 拒绝，照 `fix` 做。

每种操作都可以带 `note`，记成这个任务的一条进度。本会话持有的任务写入时不需要 `expected_version`，没人领取的任务直接 `complete`、`verify`、`block`、`wait_*` 也不需要；`edit`、`cancel`、`reopen` 和别人的任务需要，用上一次 ACK 里的 version，不要推算增量。ACK 的状态和 claim 是那次写入的快照，重放旧 op 不等于查询当前状态。出错时照错误里的 `fix` 执行。阻塞用 `block`（带 `blocked_reason`），等别的 Agent 用 `wait_agent`，等用户动手或确认用 `wait_user`（都带 `waiting_for`），等发版、等日子、等样本用 `shelve`（`until` 写日期，到那天自己回来；在等什么写在 `note` 里）。用户要换到另一台电脑接着做，用 `assign`（`assign_to` 写电脑名，`note` 写做到哪、下一步）；brief 的 `assigned` 是另一台交来的，先做它；带 `code` 时原样执行那条命令，取来那台没提交的代码。上下文压缩后调无参的 `atm_brief()`，不要重新 begin。

不要把每条命令、日志或 token 消耗写入 ATM。编排输出优先打印 `result.structuredContent ?? result.content` 一份，避免重复打印两份业务 JSON；错误也不能吞掉。完整规则见 `%LOCALAPPDATA%\AyanamiTaskManager\ATM_AGENT_GUIDE.md`。
