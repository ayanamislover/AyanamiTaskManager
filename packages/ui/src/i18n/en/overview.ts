import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { overview as zh } from "../zh-CN/overview.js";

export const overview: Messages<typeof zh> = {
  title: "Overview",
  loadingDescription: "Project status, blockers, and recent changes in one place.",
  stats: {
    aria: "Summary",
    activeProjects: "Active projects",
    activeTasks: "Tasks in progress",
    blocked: "Blocked",
    waiting: "Waiting",
    agents: "Agents online",
    sequence: (sequence) => `seq ${sequence}`,
  },
  attention: {
    title: "Project alerts",
    overdue: (project, count) =>
      `${project}: ${plural(count, { one: "# item is", other: "# items are" })} overdue`,
    staleClaims: (project, count) =>
      `${project}: ${plural(count, { one: "# stale agent claim", other: "# stale agent claims" })}`,
    unowned: (project, count) =>
      `${project}: ${plural(count, { one: "# in-progress task is", other: "# in-progress tasks are" })} unattended`,
    migrationFailed: (project) => `${project}: database migration failed`,
    restoreRequest: (requestedBy, project) =>
      `${requestedBy} asked to restore ${project} from the Trash. Approve or reject it in Projects → Trash`,
    backupFailed: "The last automatic backup failed. Check it in Settings and data tools",
  },
  recent: {
    title: "Recent changes",
    emptyTitle: "No events yet",
    emptyText: "Changes show up here once tasks are created or updated.",
  },
  quick: {
    title: "Quick tasks",
    addOrPromote: "Add or promote",
    refreshFailed: "Couldn't refresh quick tasks; showing the last loaded list.",
    loadFailed: "Couldn't load quick tasks.",
    emptyTitle: "No open quick tasks",
    emptyText: "For work that takes a few minutes and needs no breakdown.",
    completeAria: (title) => `Complete ${title}`,
    completed: "Quick task completed",
  },
  projects: {
    title: "Project status",
    emptyTitle: "No managed projects yet",
    emptyText: "Create your first project from the Projects page.",
    noMilestone: "No milestone set",
    noTargetDate: "No target date",
    active: (count) => `Active ${count}`,
    blocked: (count) => `Blocked ${count}`,
    waiting: (count) => `Waiting ${count}`,
    agents: (count) => `Agents ${count}`,
    lastActivity: (time) => `Last activity ${time}`,
  },
  inbox: {
    title: "Needs you",
    kind: {
      BLOCKED: "Blocked",
      WAITING_USER: "Waiting on you",
      VERIFYING: "In review",
    },
    emptyTitle: "Nothing needs you",
    emptyText: "Blocked tasks, tasks waiting on you, and tasks in review show up here.",
    headlineError: "Couldn't load everything that needs you. Retry below.",
    headlineLoading: "Gathering what needs you…",
    headline: (count, active) => {
      const rest = active
        ? `${plural(active, { one: "# task is", other: "# tasks are" })} in progress.`
        : "Nothing is in progress right now.";
      return count
        ? `${plural(count, { one: "# item needs", other: "# items need" })} you. ${rest}`
        : `Nothing needs you. ${rest}`;
    },
  },
  across: {
    activeDescription: "Claimed, in-progress, and in-review tasks across all managed projects.",
    blockedDescription:
      "Blocked work and work waiting on you or on another agent, gathered in one place.",
    foundActive: "no active tasks",
    foundBlocked: "nothing blocked or waiting",
    emptyActiveTitle: "No active tasks",
    emptyBlockedTitle: "Nothing blocked or waiting",
    emptyActiveText: "Tasks show up here once they're claimed or started.",
    emptyBlockedText: "No tasks are waiting on anyone else right now.",
    columns: {
      task: "Task",
      project: "Project",
      status: "Status",
      assignee: "Assignee",
      progress: "Progress",
      updatedAt: "Updated",
    },
    unassigned: "Unassigned",
  },
  shelf: {
    description: "Tasks set aside for now. A change, or the date you set, brings one back.",
    back: (day) => `Back ${day}`,
    found: "nothing on the shelf",
    emptyTitle: "Nothing on the shelf",
    emptyText: "Tasks nobody has touched for a month move here by themselves.",
    pick: "Select",
    pickTask: (key, title) => `Select ${key}: ${title}`,
    selectAll: (count) => `Select all ${count}`,
    selected: (count) => `${count} selected`,
    projectFilter: "Filter by project",
    allProjects: "All projects",
    unshelve: "Restore",
    complete: "Complete",
    cancel: "Cancel task",
    completeConfirm: {
      title: (count) => `Complete ${plural(count, { one: "# task", other: "# tasks" })}`,
      message: "Are all of these done?",
    },
    cancelPrompt: {
      title: (count) => `Cancel ${plural(count, { one: "# task", other: "# tasks" })}`,
      label: "Reason",
    },
    done: (count) => `${plural(count, { one: "# task", other: "# tasks" })} updated`,
    failed: (count) => `${plural(count, { one: "# task", other: "# tasks" })} couldn't be updated`,
  },
  quickPage: {
    title: "Quick tasks",
    description:
      "One-off, low-effort work stays in the global registry. Promote it to a project when it needs ongoing tracking.",
    targetAria: "Promotion target project",
    targetPlaceholder: "Choose a promotion target",
    titleAria: "Quick task title",
    titlePlaceholder: "Add a quick task",
    add: "Add",
    emptyTitle: "No quick tasks",
    updated: (time) => `Updated ${time}`,
    promote: "Promote",
    startAria: "Start",
    completeAria: "Complete",
    added: "Quick task added",
    promoted: (code) => `Quick task promoted to ${code}`,
  },
};
