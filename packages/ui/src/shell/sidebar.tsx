import { useEffect, useState, type ReactNode } from "react";
import { ArchiveIcon as Archive } from "@phosphor-icons/react/dist/icons/Archive";
import { CaretRightIcon as CaretRight } from "@phosphor-icons/react/dist/icons/CaretRight";
import { CheckSquareIcon as CheckSquare } from "@phosphor-icons/react/dist/icons/CheckSquare";
import { ClockCounterClockwiseIcon as ClockCounterClockwise } from "@phosphor-icons/react/dist/icons/ClockCounterClockwise";
import { FolderOpenIcon as FolderOpen } from "@phosphor-icons/react/dist/icons/FolderOpen";
import { GearSixIcon as GearSix } from "@phosphor-icons/react/dist/icons/GearSix";
import { HouseIcon as House } from "@phosphor-icons/react/dist/icons/House";
import { KeyIcon as Key } from "@phosphor-icons/react/dist/icons/Key";
import { LightningIcon as Lightning } from "@phosphor-icons/react/dist/icons/Lightning";
import { NotebookIcon as Notebook } from "@phosphor-icons/react/dist/icons/Notebook";
import { UsersThreeIcon as UsersThree } from "@phosphor-icons/react/dist/icons/UsersThree";
import { WarningCircleIcon as WarningCircle } from "@phosphor-icons/react/dist/icons/WarningCircle";
import type { Route, SidebarProject } from "../contracts.js";
import { sidebarProjectHint } from "../presentation.js";
import { useProjectReorder, type ProjectOrder } from "../hooks/use-project-reorder.js";
import { useI18n } from "../i18n/index.js";
import { Wordmark } from "./wordmark.js";

/** 没接排序时的空实现：Sidebar 在用例里会被单独渲染。 */
const NO_REORDER: ProjectOrder = {
  order: [],
  apply: (projects) => projects,
  drop: () => undefined,
  nudge: () => undefined,
};

export function Sidebar({
  route,
  setRoute,
  projects,
  brandLogoSrc,
  projectOrder,
  vault = true,
  footerStatus,
}: {
  route: Route;
  setRoute: (route: Route) => void;
  projects: SidebarProject[];
  brandLogoSrc?: string;
  projectOrder?: ProjectOrder;
  /** 宿主有没有密钥库（Mac 上没有）。 */
  vault?: boolean;
  /** 设置一行右侧的本机服务状态灯。 */
  footerStatus?: ReactNode;
}) {
  const i18n = useI18n();
  const nav = i18n.t.shell.nav;
  const activeProjects = projects.filter((project) => project.lifecycle === "ACTIVE");
  const reorder = useProjectReorder(
    activeProjects.map((project) => project.id),
    projectOrder ?? NO_REORDER,
  );
  const primary = [
    ["overview", nav.overview, House],
    ["projects", nav.projects, FolderOpen],
  ] as const;
  const workspace = [
    ["knowledge", nav.knowledge, Notebook],
    ...(vault ? ([["vault", i18n.t.vault.title, Key]] as const) : []),
    ["my", nav.my, CheckSquare],
    ["quick", nav.quick, Lightning],
    ["blockers", nav.blockers, WarningCircle],
    ["shelf", nav.shelf, Archive],
    ["agents", nav.agents, UsersThree],
    ["timeline", nav.timeline, ClockCounterClockwise],
  ] as const;
  const routeUsesWorkspace = workspace.some(([key]) => route === key);
  const [workspaceExpanded, setWorkspaceExpanded] = useState(() => {
    if (routeUsesWorkspace) return true;
    return window.localStorage.getItem("atm.workspace.expanded") === "true";
  });
  useEffect(() => {
    if (routeUsesWorkspace) setWorkspaceExpanded(true);
  }, [routeUsesWorkspace]);
  useEffect(() => {
    window.localStorage.setItem("atm.workspace.expanded", String(workspaceExpanded));
  }, [workspaceExpanded]);
  return (
    <aside className="atm-sidebar">
      <div className="atm-sidebar-inner">
        <div className="atm-brand" data-testid="window-drag-brand">
          <span className="atm-brand-mark">
            {brandLogoSrc ? (
              <img src={brandLogoSrc} alt="" aria-hidden="true" />
            ) : (
              <CheckSquare size={18} weight="bold" />
            )}
          </span>
          <Wordmark />
        </div>
        <div className="atm-nav-group atm-primary-navigation">
          <nav className="atm-nav" aria-label={nav.primaryAria}>
            {primary.map(([key, label, Icon]) => (
              <button
                key={key}
                aria-current={route === key ? "page" : undefined}
                onClick={() => setRoute(key)}
              >
                <Icon size={18} />
                <span>{label}</span>
              </button>
            ))}
          </nav>
        </div>
        <div className="atm-nav-group atm-workspace-navigation">
          <button
            type="button"
            className="atm-nav-disclosure"
            aria-expanded={workspaceExpanded}
            aria-controls="atm-workspace-navigation"
            onClick={() => setWorkspaceExpanded((expanded) => !expanded)}
          >
            <CaretRight size={16} aria-hidden="true" />
            <span>{nav.workspace}</span>
          </button>
          <nav
            className="atm-nav atm-nav-secondary atm-disclosure-body"
            id="atm-workspace-navigation"
            aria-label={nav.workspace}
            hidden={!workspaceExpanded}
          >
            {workspace.map(([key, label, Icon]) => (
              <button
                key={key}
                aria-current={route === key ? "page" : undefined}
                onClick={() => setRoute(key)}
              >
                <Icon size={18} />
                <span>{label}</span>
              </button>
            ))}
          </nav>
        </div>
        {projects.length ? (
          <div className="atm-nav-group atm-sidebar-projects">
            <div className="atm-nav-title">{nav.activeProjects}</div>
            <nav className="atm-nav atm-sidebar-project-list" aria-label={nav.activeProjects}>
              {activeProjects.map((project) => (
                <button
                  key={project.id}
                  className="atm-nav-project"
                  aria-current={route === `project:${project.code}` ? "page" : undefined}
                  aria-label={project.name}
                  title={sidebarProjectHint(project.name, i18n)}
                  onClick={() => setRoute(`project:${project.code}`)}
                  {...(projectOrder ? reorder(project.id) : {})}
                >
                  <span className="atm-nav-project-name">{project.name}</span>
                </button>
              ))}
            </nav>
          </div>
        ) : null}
        <div className="atm-sidebar-footer">
          <button
            type="button"
            className="atm-sidebar-settings"
            aria-label={nav.settings}
            aria-current={route === "settings" ? "page" : undefined}
            onClick={() => setRoute("settings")}
          >
            <GearSix size={18} />
            <span>{nav.settings}</span>
          </button>
          {footerStatus}
        </div>
      </div>
    </aside>
  );
}
