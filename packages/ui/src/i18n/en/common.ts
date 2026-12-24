import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { common as zh } from "../zh-CN/common.js";

export const common: Messages<typeof zh> = {
  ok: "OK",
  cancel: "Cancel",
  close: "Close",
  retry: "Retry",
  none: "None",
  unavailable: "Unavailable",
  unknown: "Unknown",
  unselected: "Not selected",
  loadFailed: "Couldn't load",
  backup: "Backup",
  desktopUser: "Desktop user",
  quickTask: "Quick task",
  copyFailed: (message) => `Couldn't copy: ${message}`,
  openTaskAria: (key, title) => `Open task ${key}: ${title}`,
  toggle: { on: "On", off: "Off" },
  saveSettings: "Save settings",
  reasonVerbatim: "Reason (as reported)",
  scopeProjects: "projects",
  scopeTasks: "tasks",
  incomplete: {
    title: (loading, scope) => (loading ? `Still loading ${scope}` : "Results are incomplete"),
    text: (found, error, loading) =>
      `So far: ${found}. ${
        error
          ? "Retry to be sure."
          : loading
            ? "Wait until everything is loaded to be sure."
            : "Some parts weren't read, so the results may be incomplete."
      }`,
  },
  projectsUnavailable:
    "Couldn't read the project list, so there's no telling what belongs here yet.",
  cursor: {
    loadedFailed: (count) =>
      `Loaded ${plural(count, { one: "# item", other: "# items" })}; the next page failed to load.`,
    loadedLoading: (count) =>
      `Loaded ${plural(count, { one: "# item", other: "# items" })}, loading more…`,
    loadedMore: (count) => `Loaded ${plural(count, { one: "# item", other: "# items" })}`,
    loadedAll: (count) => `Loaded all ${plural(count, { one: "# item", other: "# items" })}`,
    matchedFailed: (count) =>
      `Found ${plural(count, { one: "# item", other: "# items" })}; some tasks failed to load, so there may be more.`,
    matchedLoading: (count) =>
      `Found ${plural(count, { one: "# item", other: "# items" })}, loading more…`,
    matchedMore: (count) =>
      `Found ${plural(count, { one: "# item", other: "# items" })}; more tasks not loaded yet`,
    matchedAll: (count) => plural(count, { one: "# item", other: "# items" }),
  },
  sidebarHint: (name) => name,
  window: {
    controls: "Window controls",
    minimize: "Minimize window",
    maximize: "Maximize window",
    restore: "Restore window",
    close: "Close the window; ATM keeps running in the tray",
  },
  dayPicker: { previousMonth: "Previous month", nextMonth: "Next month" },
};
