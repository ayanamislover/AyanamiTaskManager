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
    shelf: "Shelf",
    agents: "Agents",
    timeline: "Global timeline",
    settings: "Settings",
    activeProjects: "Active projects",
  },
  search: "Search tasks, records, and projects",
  shortcuts: { search: "Ctrl K", create: "Ctrl N" },
  shortcutsMac: { search: "⌘ K", create: "⌘ N" },
  theme: {
    toDark: "Switch to dark mode",
    toLight: "Switch to light mode",
  },
  create: {
    task: "New task",
  },
  service: {
    connecting: "Connecting",
    ok: "Connected",
    error: "Error",
    nameAria: "Local service",
    unreadable: (message) => `Couldn't read the project list: ${message}`,
  },
  copied: (label) => `${label} copied`,
  recordSourceFailed: (message) => `Couldn't load the record source: ${message}`,
  projectNotFound: "Project not found. It may have been removed, or its path may have changed.",
  palette: {
    aria: "Search",
    placeholder: "Search projects, tasks, records, and quick tasks",
    project: "Project",
    emptyTitle: "No results",
    emptyText: "Try a shorter or more specific keyword.",
  },
  pagination: {
    drainLimit: "The list couldn't be loaded completely. Try again.",
    invalidPage: "The list couldn't be loaded completely. Try again.",
    missingNextCursor: "The list couldn't be loaded completely. Try again.",
    repeatedCursor: "The list couldn't be loaded completely. Try again.",
  },
};
