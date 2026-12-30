import { Fragment, createElement, type ReactNode } from "react";
import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { timeline as zh } from "../zh-CN/timeline.js";

const seq = (...parts: ReactNode[]): ReactNode => createElement(Fragment, null, ...parts);
const join = (items: readonly ReactNode[], separator: string): ReactNode[] =>
  items.flatMap((item, i) => (i ? [separator, item] : [item]));
const percent = (n: number | null) => (n === null ? "—" : `${n}%`);

export const timeline: Messages<typeof zh> = {
  showSystem: "Show system events",
  global: {
    title: "Global timeline",
    description:
      "Recent changes across all projects. System events such as automatic backups are hidden by default.",
    emptyTitle: "No events yet",
    onlySystem: (count) =>
      plural(count, {
        one: "Only 1 recent system event. Turn on “Show system events” to see it.",
        other: "Only # recent system events. Turn on “Show system events” to see them.",
      }),
    emptyText: "Changes to projects and quick tasks will show up here.",
  },
  actor: {
    SYSTEM: "System",
  },
  fallback: "Project changed",
  sentence: {
    label: (key, title) =>
      title ? (key ? seq(key, " “", title, "”") : seq("“", title, "”")) : seq(key),
    undone: (sentence) => seq(sentence, " (undone by a restore)"),
    work: {
      created: (label, status) => seq("Created task ", label, status ? seq(" as ", status) : null),
      progressed: (label, from, to, summary) =>
        seq(
          "Updated progress on ",
          label,
          from !== null || to !== null ? ` (${percent(from)} → ${percent(to)})` : null,
          summary ? seq(": ", summary) : null,
        ),
      completed: (label) => seq("Completed task ", label),
      started: (label) => seq("Started ", label),
      claimed: (label) => seq("Claimed task ", label),
      released: (label) => seq("Released task ", label),
      verificationRequested: (label) => seq("Submitted ", label, " for review"),
      waiting: (label, summary) => seq(label, " is waiting", summary ? seq(": ", summary) : null),
      cancelled: (label) => seq("Cancelled task ", label),
      reopened: (label) => seq("Reopened ", label),
      replied: (label, text) => seq("Replied on ", label, text ? seq(": ", text) : null),
      assigned: (label, computer) => seq("Handed ", label, " to ", computer),
      unassigned: (label) => seq(label, " is no longer tied to a computer"),
      shelved: (label, until) => seq("Shelved ", label, until ? ` until ${until}` : null),
      due: (label) => seq(label, " reached its date and is back"),
      dueMany: (count) =>
        `${plural(count, { one: "# shelved task", other: "# shelved tasks" })} reached the date and came back`,
      autoShelved: (count) =>
        `Shelved ${plural(count, { one: "# idle task", other: "# idle tasks" })} automatically`,
      unshelved: (label) => seq("Restored ", label),
      moved: (label) => seq("Moved task ", label),
      readied: (label) => seq(label, " moved from Backlog to Ready"),
      relations: (label, changes) =>
        seq(
          "Changed relations of ",
          label,
          changes.length ? seq(": ", ...join(changes, "; ")) : null,
        ),
      dependsOn: (keys) =>
        keys.length ? seq("depends on ", ...join(keys, ", ")) : "dependencies cleared",
      discoveredFrom: (source) => (source ? seq("discovered from ", source) : "source cleared"),
      other: (label, operation, status, summary) =>
        seq(
          label,
          operation ? seq(" (", operation, ")") : null,
          status ? seq(", status ", status) : null,
          summary ? seq(": ", summary) : null,
        ),
    },
    record: (decision, key, title, summary) =>
      seq(
        decision ? "Recorded decision" : "Added record",
        key ? seq(" ", key) : null,
        title ? seq(" “", title, "”") : null,
        summary ? seq(": ", summary) : null,
      ),
    projectUpdate: (summary) =>
      summary ? seq("Project summary: ", summary) : "Project summary updated",
    checklist: (taskKey, status) =>
      seq(
        status ? "Checklist item" : "Checklist",
        taskKey ? seq(" on ", taskKey) : null,
        status ? seq(" marked ", status) : " updated",
      ),
    checklistBatch: (taskKey, count) =>
      seq(
        "Updated checklist",
        taskKey ? seq(" on ", taskKey) : null,
        count === null ? null : `: ${plural(count, { one: "# item", other: "# items" })}`,
      ),
    checklistStatus: { TODO: "to do", DOING: "in progress", DONE: "done", SKIPPED: "skipped" },
    agentJoined: (agent, role) => seq(agent, " joined", role ? seq(" as ", role) : null),
    agentLeft: (agent, summary) =>
      seq(agent, " ended the session", summary ? seq(": ", summary) : null),
    gitContext: (agent, branch, head, dirty) =>
      seq(
        "Git context for ",
        agent,
        branch ? seq(": branch ", branch) : null,
        head ? seq(", HEAD ", head) : null,
        dirty === null ? null : dirty ? ", uncommitted changes" : ", clean working tree",
      ),
    backup: (scope, reason, code) =>
      seq(
        scope ? seq(scope, " backup") : "Backup",
        reason ? seq(" (", reason, ")") : null,
        code ? seq(": ", code) : null,
      ),
    objective: (title) => (title ? seq("Created objective “", title, "”") : "Created objective"),
    milestone: (title) => (title ? seq("Created milestone “", title, "”") : "Created milestone"),
    other: (label, key) => seq(label, key ? seq(" (", key, ")") : null),
  },
  events: {
    "quick.created": "Quick task created",
    "quick.updated": "Quick task updated",
    "quick.promoted": "Quick task promoted",
    "project.creating": "Project creation started",
    "project.created": "Project created",
    "project.archived": "Project archived",
    "project.renamed": "Project renamed",
    "project.restored": "Project restored",
    "project.restore_requested": "Agent asked to restore the project",
    "project.restore_approved": "Project restore approved",
    "project.restore_rejected": "Project restore rejected",
    "project.summary.updated": "Project summary updated",
    "project.trashed": "Project moved to the Trash",
    "project.path.attached": "Project folder linked",
    "project.update.drafted": "Project update drafted",
    "project.update.published": "Project update published",
    "objective.created": "Objective created",
    "milestone.created": "Milestone created",
    "work.created": "Task created",
    "work.updated": "Task updated",
    "work.moved": "Task moved",
    "work.relations_changed": "Task relations changed",
    "work.readied": "Task marked ready",
    "work.started": "Task started",
    "work.claimed": "Task claimed",
    "work.released": "Task released",
    "work.blocked": "Task blocked",
    "work.waiting": "Task waiting",
    "work.completed": "Task completed",
    "work.cancelled": "Task cancelled",
    "work.reopened": "Task reopened",
    "work.replied": "Replied to the agent",
    "work.assigned": "Task moved between computers",
    "work.shelved": "Task shelved",
    "work.due": "Shelved task is due",
    "work.unshelved": "Task restored",
    "work.verification_requested": "Task submitted for review",
    "work.progressed": "Task progress updated",
    "progress.added": "Task progress updated",
    "project.progress.added": "Project progress updated",
    "checklist.updated": "Checklist updated",
    "checklist.batch_updated": "Checklist items updated",
    "record.created": "Record created",
    "agent.joined": "Agent joined",
    "agent.resumed": "Agent resumed its session",
    "agent.left": "Agent left",
    "agent.force_closed": "Agent session closed",
    "agent.recovered_stale": "Stale agent claim recovered",
    "agent.git_context.updated": "Agent Git context refreshed",
    "backup.created": "Backup created",
    "backup.failed": "Backup failed",
    "backup.restored": "Backup restored",
    "database.recovered": "Project database recovered",
    "setting.updated": "Settings updated",
    "import.agenttask.applied": "Legacy task ledger imported",
  },
};
