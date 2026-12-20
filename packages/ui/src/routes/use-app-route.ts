import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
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
): void {
  useEffect(() => desktop?.onNavigate?.((next) => setRoute(next as Route)), [desktop]);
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
    agents: t.shell.nav.agents,
    timeline: t.shell.nav.timeline,
    knowledge: t.shell.nav.knowledge,
    vault: t.vault.title,
    settings: t.shell.nav.settings,
  };
  return projectName ?? titles[route] ?? t.shell.nav.workspace;
}
