import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import type { DesktopBridge, Route } from "../contracts.js";
import type { Catalog } from "../i18n/index.js";

export function useAppRouteState() {
  return useState<Route>(() => (location.hash.slice(1) as Route) || "overview");
}

export function useRouteHash(route: Route): void {
  useEffect(() => {
    location.hash = route;
  }, [route]);
}

export function useDesktopRouteNavigation(
  desktop: DesktopBridge | undefined,
  setRoute: Dispatch<SetStateAction<Route>>,
  openTask: (project: string, key: string) => void,
): void {
  // 订阅只建一次；回调每次渲染都是新的，从 ref 里取最新的那个。
  const open = useRef(openTask);
  open.current = openTask;
  useEffect(
    () =>
      desktop?.onNavigate?.((next) => {
        const task = taskFromRoute(next);
        if (task) open.current(task.project, task.key);
        else setRoute(next as Route);
      }),
    [desktop],
  );
}

/** 点了任务的系统通知，宿主发来 `task:<项目代码>:<任务 key>`（ATM-T-1330）。 */
export function taskFromRoute(route: string): { project: string; key: string } | null {
  const match = /^task:([^:]+):(.+)$/.exec(route);
  return match ? { project: match[1]!, key: match[2]! } : null;
}

export function appRouteTitle(
  route: Route,
  projectName: string | null | undefined,
  t: Catalog,
): string {
  const titles: Record<string, string> = {
    overview: t.shell.nav.overview,
    projects: t.shell.nav.projects,
    my: t.shell.nav.my,
    quick: t.shell.nav.quick,
    blockers: t.shell.nav.blockers,
    shelf: t.shell.nav.shelf,
    agents: t.shell.nav.agents,
    timeline: t.shell.nav.timeline,
    knowledge: t.shell.nav.knowledge,
    vault: t.vault.title,
    settings: t.shell.nav.settings,
  };
  return projectName ?? titles[route] ?? t.shell.nav.workspace;
}
