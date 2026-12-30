import type { ComponentProps, ReactNode } from "react";
import { MagnifyingGlassIcon as MagnifyingGlass } from "@phosphor-icons/react/dist/icons/MagnifyingGlass";
import { MoonIcon as Moon } from "@phosphor-icons/react/dist/icons/Moon";
import { PlusIcon as Plus } from "@phosphor-icons/react/dist/icons/Plus";
import { SunIcon as Sun } from "@phosphor-icons/react/dist/icons/Sun";
import { Presence } from "../components/presence.js";
import type { Route, Theme } from "../contracts.js";
import type { ProjectOrder } from "../hooks/use-project-reorder.js";
import { useT } from "../i18n/index.js";
import { isMac } from "../hooks/platform.js";
import { Sidebar } from "./sidebar.js";

export function AppShell({
  route,
  onRoute,
  projects,
  brandLogoSrc,
  projectOrder,
  vault = true,
  title,
  theme,
  statusSlot,
  content,
  paletteSlot,
  drawerSlot,
  noticeSlot,
  bannerSlot,
  onSearch,
  onToggleTheme,
  onCreate,
}: {
  route: Route;
  onRoute: (route: Route) => void;
  projects: ComponentProps<typeof Sidebar>["projects"];
  brandLogoSrc?: string;
  projectOrder?: ProjectOrder;
  vault?: boolean;
  title: string;
  theme: Theme;
  statusSlot: ReactNode;
  content: ReactNode;
  paletteSlot?: ReactNode;
  drawerSlot?: ReactNode;
  noticeSlot?: ReactNode;
  /** 外壳顶部的常驻横幅（首次升级的语言提示）：不自动消失，不是 toast。 */
  bannerSlot?: ReactNode;
  onSearch: () => void;
  onToggleTheme: () => void;
  onCreate: () => void;
}) {
  const t = useT();
  const shortcuts = isMac() ? t.shell.shortcutsMac : t.shell.shortcuts;
  const themeLabel = theme === "light" ? t.shell.theme.toDark : t.shell.theme.toLight;
  return (
    <div className="atm-shell">
      <Sidebar
        route={route}
        setRoute={onRoute}
        projects={projects}
        vault={vault}
        footerStatus={statusSlot}
        {...(brandLogoSrc ? { brandLogoSrc } : {})}
        {...(projectOrder ? { projectOrder } : {})}
      />
      <main className="atm-main" aria-label={title}>
        <header className="atm-topbar">
          <div className="atm-titlebar-edge" aria-hidden="true" />
          <div className="atm-titlebar-drag" aria-hidden="true" />
          <button className="atm-search-button" onClick={onSearch}>
            <MagnifyingGlass size={17} />
            {t.shell.search}
            <kbd>{shortcuts.search}</kbd>
          </button>
          <div className="atm-top-actions" data-testid="window-drag-actions">
            <button
              className="atm-button atm-icon-button atm-theme-toggle"
              aria-label={themeLabel}
              title={themeLabel}
              onClick={onToggleTheme}
            >
              {theme === "light" ? <Moon size={17} /> : <Sun size={17} />}
            </button>
            <button className="atm-button" onClick={onCreate}>
              <Plus size={16} />
              {route.startsWith("project:") ? t.shell.create.task : t.common.quickTask}
              <kbd>{shortcuts.create}</kbd>
            </button>
          </div>
        </header>
        {bannerSlot}
        <div className="atm-content">{content}</div>
      </main>
      {paletteSlot}
      {drawerSlot}
      <Presence present={Boolean(noticeSlot)}>
        {noticeSlot ? (
          <div className="atm-notice" role="status">
            {noticeSlot}
          </div>
        ) : null}
      </Presence>
    </div>
  );
}
