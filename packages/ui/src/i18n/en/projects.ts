import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { projects as zh } from "../zh-CN/projects.js";

export const projects: Messages<typeof zh> = {
  title: "Projects",
  description:
    "Each managed project has its own tasks, records, and movable path aliases, all kept in one local database.",
  create: "New project",
  emptyTitle: "No projects yet",
  emptyText: "Create a project to organize objectives, milestones, and tasks.",
  createFirst: "Create your first project",
  noDescription: "No description yet",
  noSourcePath: "No source folder",
  wizard: {
    title: "New project",
    steps: {
      basics: "Basics",
      goals: "Objective & milestone",
      agents: "Connect agents",
    },
    name: "Project name",
    code: "Short code",
    codePlaceholder: "Leave blank to generate one",
    path: "Source folder",
    pathPlaceholder: "Optional; fine for research or docs-only projects",
    pathHint: "Project data goes to a managed folder and is never written to the source folder.",
    description: "Short goal",
    mode: "Collaboration mode",
    objective: "Current objective",
    objectiveHint:
      "You can leave this blank for now, but tasks need an active objective before they can be created.",
    milestone: "First milestone",
    autoCode: "Auto short code",
    noPath: "No source folder",
    mcpHint:
      "Once the project is created, the MCP server recognizes it through the same local service.",
    installTo: (client) => `Install in ${client}`,
    copyConfig: "Copy generic config",
    testConnection: "Test connection",
    connection: {
      testing: "Testing…",
      ok: "Connected",
      loadingConfigs: "Loading MCP config…",
      idle: "Connection not tested yet",
    },
    browserHint:
      "You can create projects in browser preview; set up agent integrations from the desktop app's settings.",
    back: "Back",
    next: "Next",
    creating: "Creating…",
    submit: "Create and open",
    installed: (path) => `Agent config installed: ${path}`,
    installFailed: (message) => `Couldn't install the agent config: ${message}`,
    created: (code) => `Created project ${code}`,
  },
  trash: {
    aria: "Trash",
    expandAria: "Expand Trash",
    collapseAria: "Collapse Trash",
    heading: (count) => `Trash (${count ?? "—"})`,
    unreadable: "Couldn't read the Trash",
    pendingRequests: (count) =>
      plural(count, {
        one: "# agent restore request is waiting for your approval",
        other: "# agent restore requests are waiting for your approval",
      }),
    hint: "Projects are backed up before they go to the Trash; restored ones return to the list",
    pendingBadge: (count) => `${count} to approve`,
    loadFailed: "Couldn't read the Trash.",
    refreshFailed: "Couldn't refresh the Trash; showing the last loaded content.",
    requestTitle: (requestedBy) => `${requestedBy} asked to restore this project`,
    noSourceCwd: "No folder given",
    requestCount: (count) => `requested ${count} times`,
    approve: "Approve restore",
    approveAria: (name) => `Approve restoring ${name}`,
    reject: "Reject",
    rejectAria: (name) => `Reject restoring ${name}`,
    restore: "Restore project",
    restoreAria: (name) => `Restore project ${name}`,
    purge: "Delete permanently",
    purgeAria: (name) => `Permanently delete project ${name}`,
    purgeTitle: (name) => `Permanently delete ${name}`,
    purgeLabel: (code) =>
      `Type the project code ${code} to confirm. Tasks, records, and folder links are deleted for good; existing full backups are kept.`,
    restored: (code) => `Restored ${code} from the Trash`,
    purged: (code) => `Permanently deleted ${code}`,
    approved: (code, requestedBy) =>
      `Approved restoring ${code}; ${requestedBy} can get back to work`,
    rejected: (code, requestedBy) => `Rejected ${requestedBy}'s request to restore ${code}`,
  },
};
