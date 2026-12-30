import type { Messages } from "../types.js";
import { plural } from "../plural.js";
import type { settings as zh } from "../zh-CN/settings.js";

export const settings: Messages<typeof zh> = {
  title: "Settings",
  description:
    "Local service, agent integration, phone sync, automatic backups and Windows startup.",
  saved: "Settings saved",
  service: {
    title: "Service and database",
    local: "Local service",
    localHint: "Bound to 127.0.0.1 only and requires a local token",
    failedProjects: (count) =>
      plural(count, {
        one: "# project database failed its check",
        other: "# project databases failed their checks",
      }),
    sqlite: "SQLite",
    sqliteFeatures: (fts5, trigram, wal) => `FTS5 ${fts5} · trigram ${trigram} · WAL ${wal}`,
    projects: "Projects",
    projectsHint: "All projects share one database, verified with quick_check at startup",
  },
  integrations: {
    title: "Agent integration",
    scope:
      "Manages only ATM's MCP servers, its global rules block and three Skills. Backs up before writing and leaves everything else untouched.",
    memoryTitle: "Full tool surface (core + memory)",
    memoryHint:
      "On by default. Turning it off removes the static memory profile and keeps only core (tasks, progress and records all live in core), but you lose four tools: atm_search, atm_knowledge_search, atm_knowledge_get and atm_knowledge_save. Reload or restart your agent clients after switching.",
    memoryFailed: (message) => `Couldn't switch, preference not saved: ${message}`,
    memorySynced: (count) =>
      `${plural(count, { one: "Updated # agent config", other: "Updated # agent configs" })}. Reload or restart the clients to apply.`,
    memorySyncing: "Syncing",
    previewReady: (client) => `${client} change preview ready`,
    changed: (client, uninstalled) =>
      `${client} agent integration ${uninstalled ? "removed" : "updated"}`,
    previewTitle: (client) => `${client} rules change preview`,
    browserTitle: "Browser preview",
    browserText: "Automatic agent setup is only available in the desktop app.",
  },
  maintenance: {
    title: "Maintenance and Windows",
    dailyBackup: "Back up active projects at the first idle moment each day",
    dailyBackupHint:
      "If nothing changed since the last backup, the old one is reused and takes no extra space. Backups beyond the retention count are removed during maintenance.",
    dailyKeep: "Daily backups to keep",
    weeklyKeep: "Weekly backups to keep",
    otherKeep: "Manual and pre-operation backups to keep",
    loadFailed:
      "Couldn't read the backup and notification settings, so they can't be shown or changed.",
    autoLaunch: "Start at sign-in",
    autoLaunchHint: "Starts 8–45 seconds after sign-in (randomized) and stays in the tray",
  },
  notification: {
    title: "Notifications",
    groupAria: "Notification level",
    modes: {
      ALL: {
        label: "All",
        description:
          "Waiting, blockers, completions, shelved tasks that are due, tasks left unfinished, tasks handed over from another computer and maintenance failures",
      },
      CRITICAL: {
        label: "Critical only",
        description:
          "Tasks waiting on you, blockers, shelved tasks that are due, tasks left unfinished and maintenance failures",
      },
      OFF: { label: "Off", description: "Keeps running in the background without notifications" },
    },
  },
  update: {
    title: "Automatic updates",
    loading: "Reading the latest result…",
    never: "No update checks yet",
    line: (message, time, action) => `${message} · ${time}${action ? `. ${action}` : ""}`,
    badge: {
      failed: "Failed",
      ready: "Update ready",
      installing: "Installing",
      done: "Done",
      checking: "Checking",
      none: "No update",
    },
    apply: "Update now",
    check: "Check now",
    checkStarted: "Update check started",
    installStarted: "Installing the update",
    messages: {
      CHECK_FAILED: () => "Update check failed",
      DOWNLOAD_FAILED: () => "Couldn't download the update",
      VERIFY_FAILED: (version) => `The installer for ${version ?? "the new version"} is incomplete`,
      INSTALL_FAILED: () => "The update wasn't installed",
      UPDATE_SOURCE_MISSING: () => "No local update is waiting to install",
      UPDATE_SOURCE_CONSUMED: () => "The local update is installed",
      UPDATE_RUNNER_MISSING: () => "Installer not found",
      UPDATE_UNSUPPORTED: () => "Portable and source builds don't update automatically",
      CHECKING: () => "Checking for local updates",
      UPDATE_AVAILABLE: (version) =>
        `Found ${version ?? "a new version"}, downloading and verifying`,
      UP_TO_DATE: () => "You're on the latest version",
      UPDATE_READY: (version) =>
        `${version ?? "The new version"} is ready. Click "Update now" to restart and apply it`,
      INSTALLING: (version) =>
        `Installing ${version ?? "the update"}. AyanamiTaskManager reopens when it's done`,
      UPDATE_INSTALLED: (version) => `Updated to ${version ?? "the latest version"}`,
    },
    actions: {
      CHECK_FAILED:
        "Check that the installer manifest (atm-*.json) and the installer in the local update folder are complete.",
      DOWNLOAD_FAILED:
        "Make sure the update package is still in the local update folder, then try again later.",
      VERIFY_FAILED:
        "The update package is incomplete. Rebuild and deliver the complete installer.",
      INSTALL_FAILED:
        "The update wasn't installed and the current version still works. The install log is at state\\setup.log in the install folder.",
      UPDATE_SOURCE_MISSING: "No local update is waiting. Nothing to do.",
      UPDATE_SOURCE_CONSUMED: "The local update is installed and the old installer was removed.",
      UPDATE_RUNNER_MISSING: 'Installer not found. Run "ATM Repair" from the Start menu.',
      UPDATE_UNSUPPORTED: "Portable and source builds don't take part in automatic updates.",
      CHECKING: "Checking for local updates.",
      UPDATE_AVAILABLE: "Found a new version. Downloading and verifying it.",
      UP_TO_DATE: "You're on the latest version.",
      UPDATE_READY: 'The new version is ready. Click "Update now" to restart and apply it.',
      INSTALLING: "Installing the update. AyanamiTaskManager reopens when it's done.",
      UPDATE_INSTALLED: "Updated to the latest version.",
    },
    unknownAction: "The current version still works. Check the update log, then try again.",
    unknown: (code) => `Update status: ${code}`,
  },
  mcp: {
    title: "MCP connection config",
    hint: "The Streamable HTTP config contains this run's temporary endpoint and token. For a lasting setup, use stdio or the generic config.",
    configs: {
      streamableHttp: { label: "Streamable HTTP config", copy: "Copy HTTP for this run" },
      stdio: { label: "stdio config", copy: "Copy stdio" },
      generic: { label: "Generic MCP config", copy: "Generate generic config" },
      agentRule: { label: "Shortest agent rule", copy: "Copy shortest agent rule" },
    },
    copied: (label) => `${label} copied`,
    test: "Run connection test",
    testPassed: "Connection test passed",
    browserText: "MCP configs are only available in the desktop app.",
  },
};
