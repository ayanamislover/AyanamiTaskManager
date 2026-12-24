import { readFileSync, readdirSync } from "node:fs";
import { join, posix, relative } from "node:path";
import { describe, expect, it } from "vitest";

const sourceRoot = join(process.cwd(), "packages", "ui", "src");

type ProductionSource = { path: string; source: string };
type ImportEdge = { source: string; target: string };

function productionSources(root: string): ProductionSource[] {
  const files: ProductionSource[] = [];
  const visit = (directory: string) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) visit(path);
      else if (/\.(?:ts|tsx)$/u.test(entry.name) && !/\.test\.(?:ts|tsx)$/u.test(entry.name)) {
        files.push({
          path: relative(root, path).replaceAll("\\", "/"),
          source: readFileSync(path, "utf8"),
        });
      }
    }
  };
  visit(root);
  return files;
}

function importEdges(files: readonly ProductionSource[]): ImportEdge[] {
  const knownPaths = new Set(files.map((file) => file.path));
  const edges: ImportEdge[] = [];
  for (const file of files) {
    for (const match of file.source.matchAll(/(?:from\s+|import\s*)["'](\.{1,2}\/[^"']+)["']/gu)) {
      const specifier = match[1]!;
      const imported = posix.normalize(posix.join(posix.dirname(file.path), specifier));
      const candidates = imported.endsWith(".js")
        ? [`${imported.slice(0, -3)}.ts`, `${imported.slice(0, -3)}.tsx`]
        : [`${imported}.ts`, `${imported}.tsx`, posix.join(imported, "index.ts")];
      const target = candidates.find((candidate) => knownPaths.has(candidate));
      if (target) edges.push({ source: file.path, target });
    }
  }
  return edges;
}

function reverseFacadeImports(files: readonly ProductionSource[]): ImportEdge[] {
  return importEdges(files).filter(
    (edge) =>
      edge.source !== "app.tsx" &&
      edge.source !== "index.ts" &&
      (edge.target === "app.tsx" || edge.target === "index.ts"),
  );
}

function appShellForbiddenImports(source: string): string[] {
  const forbidden = ["@ayanami-task/client", "@tanstack/react-query", "../app.js", "../index.js"];
  return forbidden.filter((specifier) =>
    new RegExp(`(?:from\\s+|import\\s*)["']${specifier.replaceAll("/", "\\/")}["']`, "u").test(
      source,
    ),
  );
}

describe("UI foundation boundaries", () => {
  it("公共入口只导出 AyanamiTaskManager 与语言 Provider（ADR-018：renderer 在最外层挂它）", () => {
    const exported = readFileSync(join(sourceRoot, "index.ts"), "utf8")
      .split("\n")
      .filter((line) => line.startsWith("export"));
    expect(exported).toEqual([
      'export { AyanamiTaskManager } from "./app.js";',
      'export { LanguageProvider, useT } from "./i18n/index.js";',
      'export type { LanguageBridge, LanguageState } from "./i18n/index.js";',
    ]);
  });

  it("递归扫描 production import DAG，内部模块不反向依赖 app/index", () => {
    const sources = productionSources(sourceRoot);
    expect(sources.length).toBeGreaterThanOrEqual(15);
    expect(sources.map((file) => file.path)).toEqual(
      expect.arrayContaining([
        "app.tsx",
        "contracts.ts",
        "mcp-bridge-panel.tsx",
        "presentation.tsx",
      ]),
    );
    expect(reverseFacadeImports(sources)).toEqual([]);

    const badFixture: ProductionSource[] = [
      { path: "app.tsx", source: "export const App = {};" },
      { path: "index.ts", source: 'export { App } from "./app.js";' },
      { path: "components/deep/bad.tsx", source: 'import { App } from "../../app.js";' },
    ];
    expect(reverseFacadeImports(badFixture)).toEqual([
      { source: "components/deep/bad.tsx", target: "app.tsx" },
    ]);
  });

  it("app 使用提取后的 contracts 与 presentation，而不是保留重复声明", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    expect(app).toContain('from "./contracts.js"');
    // app 自己已经不需要 presentation 里的东西了，但那些声明必须留在 presentation 里供各页面共用。
    expect(
      productionSources(sourceRoot).some(
        (file) =>
          file.path !== "presentation.tsx" && /from "\.[./]*presentation\.js"/u.test(file.source),
      ),
    ).toBe(true);
    for (const declaration of [
      "type DesktopBridge =",
      "const statusLabels",
      "function formatTime(",
      "function AgentIntegrationBadge(",
    ]) {
      expect(app).not.toContain(declaration);
    }
  });

  it("production features 使用提取后的 select/async primitives，而 app 不保留重复组件", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const sources = productionSources(sourceRoot);
    expect(sources.some((file) => file.source.includes("components/atm-select.js"))).toBe(true);
    expect(sources.some((file) => file.source.includes("components/async-state.js"))).toBe(true);
    for (const declaration of [
      "type AtmSelectOption =",
      "function AtmSelect(",
      "function LoadingRows(",
      "function Empty(",
      "function ErrorState(",
      "function CursorLoadStatus(",
      "function PageHead(",
    ]) {
      expect(app).not.toContain(declaration);
    }
  });

  it("app 使用提取后的 dialog/theme/notice hooks，而不是保留重复生命周期", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const commandPalette = readFileSync(
      join(sourceRoot, "features", "command-palette.tsx"),
      "utf8",
    );
    for (const module of ["use-notice", "use-theme"]) {
      expect(app).toContain(`from "./hooks/${module}.js"`);
    }
    expect(commandPalette).toContain('from "../hooks/use-dialog-accessibility.js"');
    for (const declaration of [
      'const themeStorageKey = "atm.theme"',
      "function readStoredTheme(",
      "function readSystemTheme(",
      "function persistTheme(",
      "function useDialogAccessibility(",
      "const noticeTimerRef = useRef<number | null>(null)",
    ]) {
      expect(app).not.toContain(declaration);
    }
    expect(app).toContain("const { notice, notify } = useNotice();");
    expect(app).toContain("const { theme, toggleTheme } = useTheme();");
  });

  it("app 使用提取后的 route lifecycle 与 shortcuts，而不是保留重复监听", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    expect(app).toContain('from "./routes/use-app-route.js"');
    expect(app).toContain('from "./hooks/use-app-shortcuts.js"');
    for (const call of [
      "const [route, setRoute] = useAppRouteState();",
      "useRouteHash(route);",
      "useDesktopRouteNavigation(desktop, setRoute, openTask);",
      "useAppShortcuts(route, setRoute, setPalette);",
      "appRouteTitle(route, selectedProject?.name, t)",
    ]) {
      expect(app).toContain(call);
    }
    for (const duplicate of [
      "useState<Route>(() => (location.hash.slice(1) as Route)",
      "location.hash = route",
      "desktop?.onNavigate?.",
      "function isEditableTarget(",
      "const onKey = (event: KeyboardEvent)",
      'overview: "总览"',
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });

  it("app 使用提取后的 Sidebar，而不是保留重复 DOM 与 disclosure 状态", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const appShell = readFileSync(join(sourceRoot, "shell", "app-shell.tsx"), "utf8");
    expect(appShell).toContain('from "./sidebar.js"');
    for (const duplicate of [
      "function Sidebar(",
      'data-testid="window-drag-brand"',
      'window.localStorage.getItem("atm.workspace.expanded")',
      'className="atm-sidebar-footer"',
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });

  it("app 使用提取后的 AppShell，而不是保留重复 shell 与 topbar DOM", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const appShell = readFileSync(join(sourceRoot, "shell", "app-shell.tsx"), "utf8");
    expect(app).toContain('from "./shell/app-shell.js"');
    for (const duplicate of [
      '<div className="atm-shell">',
      '<main className="atm-main">',
      '<header className="atm-topbar">',
      'data-testid="window-drag-actions"',
      "搜索任务、记录和项目<kbd>Ctrl K</kbd>",
    ]) {
      expect(app).not.toContain(duplicate);
    }
    expect(appShellForbiddenImports(appShell)).toEqual([]);

    const badFixture = 'import type { AyanamiClient } from "@ayanami-task/client";';
    expect(appShellForbiddenImports(badFixture)).toEqual(["@ayanami-task/client"]);
  });

  it("app 使用提取后的 Overview 与跨项目任务 feature", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const router = readFileSync(join(sourceRoot, "routes", "app-router.tsx"), "utf8");
    expect(app).toContain('from "./routes/app-router.js"');
    expect(router).toContain('from "../features/overview.js"');
    for (const duplicate of [
      "function OverviewPage(",
      "function useAllProjectTasks(",
      "function TasksAcrossProjects(",
      '["tasks", "all", "ui"',
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });

  it("app 使用提取后的 Projects/Wizard 与 Quick features", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const router = readFileSync(join(sourceRoot, "routes", "app-router.tsx"), "utf8");
    expect(app).toContain('from "./routes/app-router.js"');
    expect(router).toContain('from "../features/projects.js"');
    expect(router).toContain('from "../features/quick.js"');
    for (const duplicate of [
      "function ProjectWizard(",
      "function ProjectsPage(",
      "function QuickPage(",
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });

  it("app 使用提取后的 Agents feature", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const router = readFileSync(join(sourceRoot, "routes", "app-router.tsx"), "utf8");
    expect(app).toContain('from "./routes/app-router.js"');
    expect(router).toContain('from "../features/agents.js"');
    expect(app).not.toContain("function AgentsPage(");
  });

  it("app 使用提取后的 Timeline feature", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const router = readFileSync(join(sourceRoot, "routes", "app-router.tsx"), "utf8");
    const project = readFileSync(join(sourceRoot, "features", "project.tsx"), "utf8");
    expect(app).toContain('from "./routes/app-router.js"');
    expect(router).toContain('from "../features/timeline.js"');
    for (const duplicate of ["function TimelineEventRow(", "function TimelinePage("]) {
      expect(app).not.toContain(duplicate);
    }
    expect(project).toContain('queryKey: ["events", project.code]');
    // 不带 since 才是最新的一页：带 0 会永远停在项目最早的 100 条（ATM-T-1328）。
    expect(project).toContain("client.events(project.code, undefined, 100)");
  });

  it("app 使用提取后的 Settings feature，而不是保留业务查询与策略面板", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const router = readFileSync(join(sourceRoot, "routes", "app-router.tsx"), "utf8");
    expect(app).toContain('from "./routes/app-router.js"');
    expect(router).toContain('from "../features/settings.js"');
    for (const duplicate of [
      "function SettingsPage(",
      'queryKey: ["settings"]',
      'queryKey: ["agent-integrations"]',
      'data-testid="update-diagnostics"',
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });

  it("Project feature 使用提取后的 Summary/Reconcile/Metrics，且五视图查询留在编排边界", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const project = readFileSync(join(sourceRoot, "features", "project.tsx"), "utf8");
    expect(project).toContain('from "./project-summary.js"');
    expect(project).toContain("<ProjectSummary");
    for (const duplicate of [
      'queryKey: ["brief", project.code]',
      'queryKey: ["agents", project.code]',
      'queryKey: ["project-updates", project.code]',
      'queryKey: ["reconciliation", project.code]',
      "reconciliationCollapsed",
      "<ProjectProjectionPanel",
      "<EngineeringMetricsPanel",
      "aria-label={s.managementAria}",
    ]) {
      expect(project).not.toContain(duplicate);
    }
    for (const retained of ['queryKey: ["events", project.code]', '["records", project.code]']) {
      expect(project).toContain(retained);
    }
    expect(app).not.toContain("function ProjectPage(");
  });

  it("Project feature 使用提取后的任务 controls 与五视图，且查询协调留在编排边界", () => {
    const project = readFileSync(join(sourceRoot, "features", "project.tsx"), "utf8");
    expect(project).toContain('from "./project-task-controls.js"');
    expect(project).toContain('from "./project-task-views.js"');
    expect(project).toContain("useProjectTaskViewState(tasks.items, closedTasks.items)");
    expect(project).toContain("<ProjectTaskControls");
    expect(project).toContain("<ProjectTaskViews");
    for (const duplicate of [
      "type ProjectTaskFilters =",
      "function ProjectTaskFilterBar(",
      "function ProjectTaskSortHeader(",
      'const [view, setView] = useState<"list"',
      '<div className="atm-board">',
      '<div className="atm-tree">',
      '<table className="atm-table">',
    ]) {
      expect(project).not.toContain(duplicate);
    }
    for (const retained of ['queryKey: ["events", project.code]', '["records", project.code]']) {
      expect(project).toContain(retained);
    }
  });

  it("app 使用提取后的 TaskDrawer，ProjectPage orchestration 位于 project feature", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const project = readFileSync(join(sourceRoot, "features", "project.tsx"), "utf8");
    expect(app).toContain('from "./features/task-drawer.js"');
    expect(app).toContain("<TaskDrawer");
    for (const duplicate of [
      "function TaskDrawer(",
      '["task", project, taskKey, "execution-sessions"]',
      "client.tasks.patchAsUser",
      "client.tasks.checklistAsUser",
      'className="atm-drawer"',
    ]) {
      expect(app).not.toContain(duplicate);
    }
    expect(project).toContain("export function ProjectPage(");
    expect(app).not.toContain("function ProjectPage(");
  });

  it("Project feature 使用四个彼此独立的 Modal features，而 app 不反向装配", () => {
    const app = readFileSync(join(sourceRoot, "app.tsx"), "utf8");
    const project = readFileSync(join(sourceRoot, "features", "project.tsx"), "utf8");
    for (const name of [
      "create-task-modal",
      "create-record-modal",
      "project-update-modal",
      "project-data-modal",
    ]) {
      expect(project).toContain(`from "./${name}.js"`);
      expect(app).not.toContain(`from "./features/${name}.js"`);
    }
    for (const duplicate of [
      "function CreateTaskModal(",
      "function CreateRecordModal(",
      "function ProjectUpdateModal(",
      "function ProjectDataModal(",
    ]) {
      expect(app).not.toContain(duplicate);
    }
  });
});
