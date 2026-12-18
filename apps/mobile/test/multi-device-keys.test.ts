import { describe, expect, it } from "vitest";
import {
  AckDocSchema,
  CommandDocSchema,
  ProjectDocSchema,
  TASK_KEY_PATTERN,
  type ProjectDoc,
  type ProjectHead,
} from "@ayanami-task/sync-protocol";
import { applyHead, applyProject, emptySnapshot, findTask } from "../src/data/snapshot.js";

// 电脑之间开着同步时（ADR-019，ATM-D-796），另一台电脑建的任务编号带机器段 `S<n>`（`ATM-S1-T-0001`），
// 原机器的任务不带（`ATM-T-0001`）。手机协议不变：卡片、上级、派单命令与回执里的编号都按 TASK_KEY_PATTERN 认，
// 带机器段的照样认得。
const SPACE = "0123456789abcdef01234567";
const AT = "2026-12-13T08:00:00.000Z";

const doc: ProjectDoc = {
  v: 1,
  code: "ATM",
  name: "ATM 项目",
  at: AT,
  tasks: [
    {
      key: "ATM-T-0001",
      title: "原机器的任务",
      type: "TASK",
      status: "IN_PROGRESS",
      priority: "NORMAL",
      progress: 0,
      updatedAt: AT,
    },
    {
      key: "ATM-S1-T-0001",
      title: "笔记本建的任务",
      type: "TASK",
      status: "READY",
      priority: "HIGH",
      progress: 0,
      updatedAt: AT,
    },
    {
      key: "ATM-S12-T-0042",
      title: "笔记本任务的子任务",
      type: "SUBTASK",
      status: "DONE",
      priority: "NORMAL",
      progress: 100,
      parent: "ATM-S1-T-0001",
      updatedAt: AT,
    },
  ],
};

describe("多台电脑的编号在手机上照常可用", () => {
  it("带机器段的卡片编号与上级编号通过快照校验，手机按编号找得到", () => {
    const parsed = ProjectDocSchema.parse(doc);
    const head: ProjectHead = {
      code: "ATM",
      name: "ATM 项目",
      h: "0123456789abcdef0123",
      d: "digest",
      counts: { active: 2, ready: 1, inProgress: 1, blocked: 0, waitingUser: 0, doneRecent: 1 },
      updatedAt: AT,
    };
    const snapshot = applyProject(
      applyHead(emptySnapshot(SPACE, `https://relay.example.com|atm|${SPACE}`), {
        v: 1,
        host: { id: "pc-0123456789ab", name: "台式机", app: "atm/3.0.0" },
        at: AT,
        dispatch: { enabled: true, mode: "auto", running: 0 },
        projects: [head],
      }),
      head,
      parsed,
    );
    expect(findTask(snapshot, "ATM", "ATM-S1-T-0001")?.title).toBe("笔记本建的任务");
    expect(findTask(snapshot, "ATM", "ATM-S12-T-0042")?.parent).toBe("ATM-S1-T-0001");
    // 代码本身带连字符的项目也一样：只在最后一个 -T- 处切开。
    expect(TASK_KEY_PATTERN.test("MY-APP-S3-T-0007")).toBe(true);
  });

  it("对另一台电脑建的任务派单：命令与回执的编号都合法", () => {
    const command = CommandDocSchema.parse({
      v: 1,
      id: "m-0123456789ab.0000000000000abcdef01",
      device: { id: "m-0123456789ab", name: "手机" },
      at: AT,
      type: "task.dispatch",
      body: { project: "ATM", key: "ATM-S1-T-0001" },
    });
    expect(command.type === "task.dispatch" && command.body.key).toBe("ATM-S1-T-0001");
    const ack = AckDocSchema.parse({
      v: 1,
      id: command.id,
      at: AT,
      ok: true,
      result: { project: "ATM", key: "ATM-S1-T-0001", dispatch: { run: "run-1", state: "queued" } },
    });
    expect(ack.ok && ack.result.key).toBe("ATM-S1-T-0001");
  });

  it("改号后的 `~` 后缀写法手机不认：电脑现在不会输出它（自动改号关着，规格 §12）", () => {
    // 这条是边界记录：一旦打开自动改号，快照里的卡片会整份校验不过，得先在电脑侧换成手机认得的写法。
    for (const key of ["ATM-S2-T-0001~7RX4QD", "ATM~01JZ0000000000000000000000"]) {
      expect(TASK_KEY_PATTERN.test(key)).toBe(false);
      expect(
        ProjectDocSchema.safeParse({ ...doc, tasks: [{ ...doc.tasks[0], key }] }).success,
      ).toBe(false);
    }
  });
});
