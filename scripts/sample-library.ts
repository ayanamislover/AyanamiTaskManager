/**
 * 真实规模的样本库（ATM 3 规格 08 §1）：100 个项目、主项目 PFM 里 1 万条任务、4 万条检索文档。
 * budget-measure 每次由候选自己建一份：项目与任务经 Agent HTTP 写进一个全新的数据根，检索文档在宿主
 * 退出之后直接插进库里（它们没有对应的记录，接口建不出来）。
 */
import { performance } from "node:perf_hooks";
import { DatabaseSync } from "node:sqlite";
import { agentFetch } from "./agent-fetch.js";

export const SAMPLE = { projects: 100, workItems: 10_000, searchDocuments: 40_000 } as const;
/** 一次最多建多少条任务（Agent 接口的上限）。 */
const BATCH = 50;

/** 宿主在跑：项目与任务经 Agent HTTP 写。返回用了多久。 */
export async function seedProjects(
  runtime: { endpoint: string; token: string },
  sample: { projects: number; workItems: number } = SAMPLE,
): Promise<number> {
  const started = performance.now();
  const post = async (path: string, body: object) => {
    const response = await agentFetch(`${runtime.endpoint}${path}`, {
      method: "POST",
      headers: { authorization: `Bearer ${runtime.token}`, "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    const text = Buffer.from(await response.arrayBuffer()).toString("utf8");
    if (!response.ok)
      throw new Error(`样本库写入失败：${path} → ${response.status} ${text.slice(0, 300)}`);
    return JSON.parse(text) as Record<string, unknown>;
  };
  for (let index = 0; index < sample.projects; index += 1)
    await post("/api/v1/projects", {
      name: index === 0 ? "预算基准" : `预算项目 ${index}`,
      code: index === 0 ? "PFM" : `P${String(index).padStart(3, "0")}`,
      op_id: `sample-project-${index}`,
    });
  const begun = await post("/api/v1/sessions", {
    project_code: "PFM",
    mode: "project",
    agent_id: "sample-library",
    client_kind: "release-drill",
  });
  const session = begun.session;
  if (typeof session !== "string") throw new Error("样本库：开会话没有返回 session");
  for (let from = 0; from < sample.workItems; from += BATCH)
    await post("/api/v1/projects/PFM/work-items", {
      op_id: `sample-tasks-${from}`,
      session,
      items: Array.from({ length: Math.min(BATCH, sample.workItems - from) }, (_, offset) => {
        const index = from + offset;
        return {
          client_ref: `t${index}`,
          title: `预算任务 ${String(index).padStart(5, "0")}`,
          description: `真实规模样本任务 ${index}`,
          priority: index % 20 === 0 ? "HIGH" : "NORMAL",
          status: index % 3 === 0 ? "BACKLOG" : "READY",
        };
      }),
    });
  return Math.round(performance.now() - started);
}

/** 宿主已经退出：检索文档直接插进 `N\data\atm.sqlite`，全文索引由库里的触发器跟上。 */
export function seedSearchDocuments(
  databasePath: string,
  count: number = SAMPLE.searchDocuments,
): void {
  const db = new DatabaseSync(databasePath);
  try {
    const project = db.prepare("SELECT id FROM projects WHERE code = 'PFM'").get() as {
      id: string;
    };
    const insert = db.prepare(
      "INSERT INTO search_docs (project_id, entity_type, entity_id, entity_key, title, body, updated_at) VALUES (?, 'RECORD', ?, ?, ?, ?, ?)",
    );
    const now = new Date().toISOString();
    db.exec("BEGIN IMMEDIATE");
    for (let index = 0; index < count; index += 1)
      insert.run(
        project.id,
        `budget-document-${index}`,
        `DOC-${index}`,
        `中文预算文档 ${index}`,
        `项目验证关键词 任务管理 本地优先 第 ${index} 条`,
        now,
      );
    db.exec("COMMIT");
    db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
  } finally {
    db.close();
  }
}
