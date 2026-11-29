---
name: atm-review
description: 在 ATM 里发起独立复核（peer review），或以 REVIEWER 身份领取复核任务、按统一标准审查并提交结论。
metadata:
  atm-integration-version: 1
---

# ATM Review

一次复核 = 一个 `type: "REVIEW"` 的任务 + 一次 `review_request` + 一次 `review_submit`。审查标准、材料包、finding 写法与结论判定见同目录的 `standards.md`，两方都要读。

## 发起复核

1. **留好关口**：规划时就给要复核的任务带一条必证检查项 `{title: "独立复核通过", evidence_required: true}`。检查项只能在建任务时带；已有任务没有这一条，就建一个带它的子任务当复核关口。
2. **冻结候选**：改动提交到分支，工作树干净。按标准 §3 算候选哈希，至少有 `git.head`。
3. **建 REVIEW 任务**：`atm_task_create`，`type: "REVIEW"`，`parent` 是带检查项的那个任务，`assignee_agent_id` 写复核方的 agent_id，`description` 写材料包（标准 §2）。不要自己领取它。
4. **绑定**：`atm_task_patch(task_key: <REVIEW 任务>, operation: "review_request", expected_version, parent_checklist_id, expected_parent_checklist_version, candidate_hashes)`。检查项的 `id` 与 `version` 从 `atm_task_get(<父任务>, view: "full")` 的 `checklist[]` 里取。
5. **交给复核方**：通知对方（CAH，或直接启动另一个 Agent），把 REVIEW 任务的 key 给它。父任务转 `wait_agent`。复核期间不动候选。
6. **候选非改不可时，先关掉这一轮**：REVIEW 任务还没被领取，就自己 `cancel`（带 `expected_version`）。已经被复核方领取了，`cancel` 会被领取守卫拒绝（`CLAIM_NOT_OWNED`），这时请复核方把已有的发现按 `CHANGES_REQUESTED` 提交、报告里注明候选被取代；对方来不及写报告，就请它 `release`，你再 `cancel`。这一轮变成 DONE 或 CANCELLED 之后再改候选，然后从第 2 步重新发起。
7. **收结论**：`APPROVED` 时父任务的那条检查项已经自动变成 DONE。`CHANGES_REQUESTED` 时按标准 §8 逐条回应，修好后从第 2 步建新的 REVIEW 任务（一个 REVIEW 任务只能绑定一次请求），迭代到 `APPROVED`。

## 领取并审查

1. **开 REVIEWER 会话**：`atm_begin(role: "REVIEWER")`，agent_id 必须和发起方不同。之后每次写入都显式带这个 `session`。
2. **读任务**：`atm_task_get(<REVIEW 任务>, view: "full")`。`description` 是材料包，`review_request` 是绑定的请求：`key`、父任务与检查项、`expected_candidate_hashes`。然后 `atm_task_patch(operation: "start")` 领取。
3. **核候选**：在本地按标准 §3 重算哈希，与 `expected_candidate_hashes` 逐项比对。对不上就停下，`block` 并写明差异。
4. **审查**：按标准 §4 的顺序审，finding 按 §5 写，报告按 §7 写到材料包指定的位置。动态实验之前先写暂定结论。
5. **发起方要求作废这一轮时**：把已有的发现按 `CHANGES_REQUESTED` 提交，报告里注明候选被取代；来不及写报告就 `release`，让发起方取消。不要在候选已经变了之后接着审。
6. **提交**：按标准 §6 判定结论，`atm_task_patch(task_key: <REVIEW 任务>, operation: "review_submit", expected_version, request_key, verdict, candidate_hashes, evidence)`。`candidate_hashes` 原样回填绑定值；`evidence` 只收对象，至少带报告：`{kind: "file", value: <报告路径>}`，关键检查加 `{kind: "test_result", value: <命令与结果>}`。提交后 REVIEW 任务自动 DONE，并写一条 VERIFICATION 记录。
7. **收尾**：`atm_end`。审查中发现的、不属于这次候选的问题，另建 WorkItem 并用 `discovered_from` 指向 REVIEW 任务。

## 常见错误

- `REVIEW_SELF_NOT_ALLOWED`：发起方和复核方是同一个 agent_id。换一个 Agent 来审。
- `REVIEWER_SESSION_REQUIRED` / `REVIEWER_REQUIRED`：提交用的不是 REVIEWER 会话，照错误里的 `fix` 先 `atm_begin(role: "REVIEWER")`。
- `REVIEW_IDENTITY_MISMATCH`：REVIEW 任务不是由提交用的这个会话领取的（`detail.reason` 是 `REVIEW_TASK_UNCLAIMED` 或 `REVIEW_TASK_CLAIMED_BY_OTHER_SESSION`）。用同一个 REVIEWER 会话先 `start`，再提交。
- `CANDIDATE_HASH_MISMATCH`：看 `missing` / `extra` / `mismatch`。候选变了就是这一轮作废，不要改绑。
- `REVIEW_BINDING_MISMATCH`：REVIEW 任务的 `parent` 不是检查项所在的任务。REVIEW 任务要直接挂在那个任务下面。
- `REVIEW_REQUEST_CONFLICT`：这个 REVIEW 任务已经绑过请求。再审要新建 REVIEW 任务。

完整规则见 `%LOCALAPPDATA%\AyanamiTaskManager\ATM_AGENT_GUIDE.md`。
