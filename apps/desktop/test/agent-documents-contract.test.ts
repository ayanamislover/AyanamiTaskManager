import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { MCP_RUNTIME_LINK, MCP_SHIM_FILENAME } from "../../../scripts/mcp-shim-path.js";

// 随包给 Agent 读的 Guide 与文档里，哪些话必须在、哪些旧说法不许回来。Agent 只照文档做，
// 写错一句就是所有会话一起做错；仓库里的这几份原样进包（packaged-smoke 逐字节核对）。
const read = (path: string) => readFileSync(join(process.cwd(), path), "utf8");
const guide = read("ATM_AGENT_GUIDE.md");
const integration = read("docs/agent-integration.md");

describe("随包 Agent 文档的契约", () => {
  it("写清自动注册、begin 幂等与拆分规则", () => {
    expect(integration).toContain("认不出项目时报 `PROJECT_REQUIRED`");
    expect(integration).toContain("allow_project_create: true");
    expect(integration).toContain("### begin 的幂等");
    expect(integration).toContain("`IDEMPOTENCY_CONFLICT`");
    expect(integration).not.toContain("ATOMIC_BEGIN_REQUIRES_EXISTING_PROJECT");
    expect(integration).not.toContain("若项目未注册，先由用户确认是否创建");
    expect(integration).toContain("拆成多个可独立完成和验收的子 WorkItem");
    expect(guide).toContain("拆成可以独立完成和验收的子任务");
  });

  it("与 surface v6、两个 Profile 和真实发现文件保持一致", () => {
    expect(guide).toContain("MCP surface `v6`");
    expect(guide).toContain("AyanamiTaskManager3\\runtime\\daemon.json");
    expect(guide).toContain("`endpoint`、`token`、`pid`");
    expect(guide).toContain("ayanami-task-manager-core");
    expect(guide).toContain("ayanami-task-manager-memory");
    // actions 只作为旧配置的别名出现。
    expect(guide).toContain("`ayanami-task-manager-actions` 照常可用：它是 core 的别名");
    expect(guide).toContain('atm_record(kind: "ATM_FEEDBACK"');
    expect(guide).toContain("`atm_knowledge_search`");
    expect(guide).toContain("`id@revisionId`");
    expect(guide).toContain("不会自动上传到 GitHub 或任何外部服务");
    expect(guide).toContain('operation: "checklist"');
    expect(guide).toContain("`expected_checklist_version`");
    expect(guide).not.toContain("`atm_checklist`");
    expect(integration).toContain("当前为 6");
    expect(integration).toContain("MCP 登记两个 Profile");
    expect(integration).toContain("topic=atm-agent-feedback");
    expect(integration).toContain("`atm_knowledge_get`");
    expect(integration).toContain("local-knowledge.md");
    expect(integration).not.toContain("`atm_checklist`");
    for (const content of [guide, integration]) {
      expect(content).toContain("### 写入回执（自动生成）");
      expect(content).toContain("`entities_truncated`");
      expect(content).toContain('"name": "atm_search"');
      expect(content).not.toContain("`projection`");
    }
  });

  it("写清 atm_search 最多 8 个词", () => {
    expect(guide).toMatch(/`atm_search`[^\n]*最多 8 个词，超出直接报错/u);
  });

  // §7 的路由表与 §8 的派单规则现在仍然照做，Rust 与 packages/client 的注释按节号引用它们；文档清理时容易连着
  // 旧实现的说法一起删掉。
  it("手机同步文档保留被引用的节号与整张路由表", () => {
    const mobile = read("docs/mobile-sync.md");
    for (const heading of ["## 1. ", "## 3. ", "## 5. ", "## 6. ", "## 7. ", "## 8. ", "## 9. "])
      expect(mobile.split("\n").filter((line) => line.startsWith(heading))).toHaveLength(1);
    const routes = [
      ...mobile.matchAll(/^\| (GET|PUT|POST|DELETE) +\| `(\/api\/v1\/[^`]+)`/gmu),
    ].map((match) => `${match[1]} ${match[2]}`);
    expect(routes).toEqual([
      "GET /api/v1/sync/status",
      "PUT /api/v1/sync/config",
      "POST /api/v1/sync/test",
      "POST /api/v1/sync/pairing",
      "POST /api/v1/sync/reset",
      "GET /api/v1/dispatch/status",
      "PUT /api/v1/dispatch/config",
      "POST /api/v1/projects/:code/ui/work-items/:key/dispatch",
      "POST /api/v1/dispatch/runs/:run/cancel",
    ]);
  });

  // Agent 读着 Guide 手工配置时，写出来的东西必须和 ATM 自己安装的一模一样（native/agents/src/env.rs）。
  it("手工配置写的就是 ATM 自己装的那一份", () => {
    const shimPath = `%LOCALAPPDATA%\\AyanamiTaskManager\\${MCP_RUNTIME_LINK}\\resources\\${MCP_SHIM_FILENAME}`;
    const commands = guide.match(/^claude mcp add-json .*$/gmu) ?? [];
    // surface v6 只登记 core 与 memory；actions 是 core 的别名，只为旧配置保留。
    expect(commands).toHaveLength(2);
    for (const [index, profile] of ["core", "memory"].entries()) {
      const json = /'(\{.*\})'/u.exec(commands[index] ?? "")?.[1] ?? "{}";
      expect(JSON.parse(json)).toEqual({ command: "<atm-mcp.exe>", args: ["--profile", profile] });
    }
    expect(guide).toContain(`\`<atm-mcp.exe>\` 是 \`${shimPath}\``);
    // 便携版没有安装事务建的 current 链接，配置落在解压目录本身。
    const portable = read("docs/portable-usage.md");
    expect(portable).toContain(`命令指向解压目录下的 \`resources\\${MCP_SHIM_FILENAME}\``);
    expect(portable).not.toContain(shimPath);
    // 3.0 没有 Node 宿主，Guide 不再教 --mcp-stdio 回落。
    expect(guide).not.toContain("--mcp-stdio");
    expect(read("docs/troubleshooting.md")).toContain(
      `使用 \`${shimPath}\`，参数只有 \`--profile <name>\`，不带环境变量`,
    );
  });
});
