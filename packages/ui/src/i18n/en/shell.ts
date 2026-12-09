import type { Messages } from "../types.js";
import type { shell as zh } from "../zh-CN/shell.js";

export const shell: Messages<typeof zh> = {
  nav: {
    primaryAria: "Main navigation",
    workspace: "Workspace",
    overview: "Overview",
    projects: "Projects",
    knowledge: "Knowledge base",
    my: "Active tasks",
    quick: "Quick tasks",
    blockers: "Blocked & waiting",
    agents: "Agents",
    timeline: "Global timeline",
    settings: "Settings",
    activeProjects: "Active projects",
  },
  search: "Search tasks, records, and projects",
  shortcuts: { search: "Ctrl K", create: "Ctrl N" },
  theme: {
    toDark: "Switch to dark mode",
    toLight: "Switch to light mode",
  },
  create: {
    task: "New task",
    quick: "Quick task",
  },
  service: {
    connecting: "Connecting",
    ok: "Online",
    error: "Error",
    nameAria: "Local service",
    unreadable: (message) => `Couldn't read the project list: ${message}`,
  },
  copied: (label) => `${label} copied`,
  recordSourceFailed: (message) => `Couldn't load the record source: ${message}`,
  projectNotFound: "Project not found. It may have been removed, or its path may have changed.",
  palette: {
    aria: "Search",
    placeholder: "Search tasks, records, blockers, and quick tasks",
    emptyTitle: "No results",
    emptyText: "Try a shorter or more specific keyword.",
    quickTask: "Quick task",
  },
  pagination: {
    drainLimit: "Paged read hit the safety limit; continue with the resume cursor",
    invalidPage: "A page came back in an invalid shape",
    missingNextCursor: "A page said hasMore=true but returned no nextCursor",
    repeatedCursor: "A page returned a cursor that was already seen",
  },
};
