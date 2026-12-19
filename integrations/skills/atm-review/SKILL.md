---
name: atm-review
description: 在 ATM 里发起独立复核（peer review），或以 REVIEWER 身份领取复核任务、按统一标准审查并提交结论。
metadata:
  atm-integration-version: 2
---

# ATM Review

一次复核 = 一个 `type: "REVIEW"` 的任务 + 一次 `review_request` + 一次 `review_submit`。审查标准、材料包、finding 写法与结论判定见同目录的 `standards.md`，两方都要读。

## 发起复核

1. **留好关口**：规划时就给要复核的任务带一条必证检查项 `{title: "独立复核通过", evidence_required: true}`。检查项只能在建任务时带；已有任务没有这一条，就建一个带它的子任务当复核关口。
2. **冻结候选**：改动提交到分支，工作树干净。按标准 §3 算候选哈希，至少有 `git.head`。
3. **建 REVIEW 任务**：`atm_task_create`，`type: "REVIEW"`，`parent` 是带检查项的那个任务，`assignee_agent_id` 写复核方的 agent_id，`description` 写材料包（标准 §2）。不要自己领取它。
4. **绑定**：`atm_task_patch(task_key: <REVIEW 任务>, operation: "review_request", expected_version, parent_checklist_id, expected_parent_checklist_version, candidate_hashes, scenario, risk)`。检查项的 `id` 与 `version` 从 `atm_task_get(<父任务>, view: "full")` 的 `checklist[]` 里取。`scenario` 一句话写使用场景（例如「本机单用户，可手工兜底」），`risk` 写 `LOW` / `NORMAL` / `HIGH`（标准 §1）；复核方只对这个场景下可达的问题判阻塞。后续轮次不写就沿用上一轮的。
5. **交给复核方**：回执里 `dispatch.state` 是 `QUEUED`（用户在设置里打开了评审派单）时，ATM 会自己把这一轮派给评审方（默认 codex，只读）并代为提交结论，不用再找人；`NOT_QUEUED` 表示 REVIEW 任务不是 READY，ATM 不会派（照 `next` 做）；进展在父任务 brief 的 `currentTask.review.dispatch`：`QUEUED`、`RUNNING`，失败是 `FAILED` 并带 `reason` 与 `fix`（REVIEW 任务同时被 block）。没有 `dispatch` 或是 `NOT_QUEUED` 时，通知对方（CAH，或直接启动另一个 Agent），把 REVIEW 任务的 key 给它。两种情况父任务都转 `wait_agent`，复核期间不动候选。
6. **候选非改不可时，先关掉这一轮**：REVIEW 任务还没被领取，就自己 `cancel`（带 `expected_version`）。已经被复核方领取了，`cancel` 会被领取守卫拒绝（`CLAIM_NOT_OWNED`），这时请复核方把已有的发现按 `CHANGES_REQUESTED` 提交、报告里注明候选被取代；对方来不及写报告，就请它 `release`，你再 `cancel`。这一轮变成 DONE 或 CANCELLED 之后再改候选，然后从第 2 步重新发起。
7. **收结论**：`APPROVED` / `APPROVED_WITH_FOLLOWUPS` 时父任务的那条检查项已经自动变成 DONE；后者附带的非阻塞发现已经各自成了跟进任务（LOW、BACKLOG、不挂在父任务下、不挡完成），key 在回执的 `followups` 里，被审任务完成前 brief 的 `currentTask.review.followups` 也一直列着仍在 BACKLOG 的那些；不在这一轮修，要做时再把它们转 `ready`。`CHANGES_REQUESTED` 时只修阻塞项（标准 §8），修好后从第 2 步建新的 REVIEW 任务（一个 REVIEW 任务只能绑定一次请求）。
8. **轮次预算**：同一任务连续 2 轮 `CHANGES_REQUESTED` 之后，第 3 次 `review_request` 必须带 `note`，写重新评估：缩范围、接受风险并写进文档、换方案，或者请用户决定。不带会被拒绝（`REVIEW_REEVALUATION_REQUIRED`，`fix` 是补上 `note` 的同一调用，占位要换成真实结论）。brief 的 `currentTask.review.reevaluationRequired` 会提前标出来。

## 领取并审查

1. **开 REVIEWER 会话**：`atm_begin(role: "REVIEWER")`，agent_id 必须和发起方不同。之后每次写入都显式带这个 `session`。
2. **读任务**：`atm_task_get(<REVIEW 任务>, view: "full")`。`description` 是材料包，`review_request` 是绑定的请求：`key`、父任务与检查项、`expected_candidate_hashes`，声明过的 `scenario` / `risk` 与第几轮 `round`（brief 的 `currentTask.review` 也有）。然后 `atm_task_patch(operation: "start")` 领取。
3. **核候选**：在本地按标准 §3 重算哈希，与 `expected_candidate_hashes` 逐项比对。对不上就停下，`block` 并写明差异。
4. **审查**：按标准 §4 的顺序审，finding 按 §5 写，报告按 §7 写到材料包指定的位置。动态实验之前先写暂定结论。只对声明场景下可达的问题判阻塞（§5）。第 2 轮起是增量复核（§8）：只审增量与上一轮的阻塞项。
5. **发起方要求作废这一轮时**：把已有的发现按 `CHANGES_REQUESTED` 提交，报告里注明候选被取代；来不及写报告就 `release`，让发起方取消。不要在候选已经变了之后接着审。
6. **提交**：按标准 §6 判定结论，`atm_task_patch(task_key: <REVIEW 任务>, operation: "review_submit", expected_version, request_key, verdict, candidate_hashes, evidence, followups)`。没有阻塞、但有非阻塞发现时用 `APPROVED_WITH_FOLLOWUPS`，`followups` 每条一句话（最多 20 条），ATM 会各建一个跟进任务；`CHANGES_REQUESTED` 也可以带 `followups` 把非阻塞的那部分分流出去；`APPROVED` 不带 `followups`。`candidate_hashes` 原样回填绑定值；`evidence` 只收对象，至少带报告：`{kind: "file", value: <报告路径>}`，关键检查加 `{kind: "test_result", value: <命令与结果>}`。提交后 REVIEW 任务自动 DONE，并写一条 VERIFICATION 记录。
7. **收尾**：`atm_end`。审查中发现的、不属于这次候选的问题，另建 WorkItem 并用 `discovered_from` 指向 REVIEW 任务。

## 常见错误

- `REVIEW_SELF_NOT_ALLOWED`：发起方和复核方是同一个 agent_id。换一个 Agent 来审。
- `REVIEWER_SESSION_REQUIRED` / `REVIEWER_REQUIRED`：提交用的不是 REVIEWER 会话，照错误里的 `fix` 先 `atm_begin(role: "REVIEWER")`。
- `REVIEW_IDENTITY_MISMATCH`：REVIEW 任务不是由提交用的这个会话领取的（`detail.reason` 是 `REVIEW_TASK_UNCLAIMED` 或 `REVIEW_TASK_CLAIMED_BY_OTHER_SESSION`）。用同一个 REVIEWER 会话先 `start`，再提交。
- `CANDIDATE_HASH_MISMATCH`：看 `missing` / `extra` / `mismatch`。候选变了就是这一轮作废，不要改绑。
- `REVIEW_BINDING_MISMATCH`：REVIEW 任务的 `parent` 不是检查项所在的任务。REVIEW 任务要直接挂在那个任务下面。
- `REVIEW_REQUEST_CONFLICT`：这个 REVIEW 任务已经绑过请求。再审要新建 REVIEW 任务。
- `REVIEW_REEVALUATION_REQUIRED`：已连续 2 轮 `CHANGES_REQUESTED`。先重新评估，写进 `note` 再发起。
- `INVALID_ARGUMENT`（`field: "followups"`）：`APPROVED` 带了 `followups`，或 `APPROVED_WITH_FOLLOWUPS` 没带。

完整规则见 `%LOCALAPPDATA%\AyanamiTaskManager\ATM_AGENT_GUIDE.md`。
