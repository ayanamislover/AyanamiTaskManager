import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { reconcile as zh } from "../zh-CN/reconcile.js";

export const reconcile: Messages<typeof zh> = {
  aria: "Task reconciliation",
  toggle: (collapsed) =>
    collapsed ? "Expand task reconciliation" : "Collapse task reconciliation",
  checkFailed: "Reconciliation check failed",
  checking: "Checking for tasks to reconcile…",
  nothing: "Nothing to reconcile",
  attention: (count) =>
    plural(count, { one: "# task needs reconciling", other: "# tasks need reconciling" }),
  empty: "No tasks need reconciling right now",
  classification: {
    ACTIVE: "OK",
    LEASE_EXPIRED_ONLINE: "Online, claim expired",
    STALLED: "Stalled",
    CLOSABLE_PARENT: "Ready to close",
    UNOWNED: "Unattended",
    POSSIBLY_COMPLETE: "Possibly done",
  },
  suggested: {
    ACTIVE: "Nothing to reconcile. Carry on from the task's current status.",
    LEASE_EXPIRED_ONLINE:
      "First check whether the agent is still working. Release or take over the claim only if you need to.",
    STALLED:
      "Check the last progress and evidence, then release the task yourself or let a new session take it over.",
    CLOSABLE_PARENT:
      "All subtasks are finished. Check the acceptance criteria and complete it, or cancel it with a reason if it's no longer needed.",
    UNOWNED:
      "No one is on it. Check the last progress and evidence: if it's done, submit it for review or complete it; if not, send it back to Ready or let a new session pick it up; if it's no longer needed, cancel it with a reason.",
    POSSIBLY_COMPLETE:
      "Check the artifacts against the acceptance criteria by hand. If they hold up, claim, review and complete it as usual.",
  },
  age: {
    justNow: "under a minute",
    minutes: (count) => plural(count, { one: "# minute", other: "# minutes" }),
    hours: (count) => plural(count, { one: "# hour", other: "# hours" }),
    days: (count) => plural(count, { one: "# day", other: "# days" }),
  },
  lasted: (age) => `for ${age}`,
  clues: {
    progress: (percent) => `Progress ${percent}%`,
    evidence: "Has evidence",
  },
  session: (name, state) => `Session: ${name} · ${state}`,
  evidencePaths: (paths) => `Artifacts found: ${paths.join(", ")}`,
  actionsAria: (taskKey) => `Actions for ${taskKey}`,
  actions: {
    verify: "Submit for review",
    release: "Back to Ready",
    complete: "Complete",
    cancel: "Cancel",
  },
  cancelPrompt: {
    title: (taskKey) => `Cancel ${taskKey}`,
    label: "Reason for cancelling",
    confirm: "Cancel task",
  },
  gate: {
    title: (taskKey) => `${taskKey} can't be completed yet`,
    openTask: "Open task",
    checklist: (count) =>
      plural(count, {
        one: "1 checklist item isn't done",
        other: "# checklist items aren't done",
      }),
    evidence: (count) =>
      plural(count, {
        one: "1 checklist item needs evidence",
        other: "# checklist items need evidence",
      }),
    child: (key) => `Subtask ${key} isn't finished`,
    blocker: (key) => `Blocker ${key} isn't cleared`,
    dependency: (key, cancelled) =>
      `Dependency ${key} ${cancelled ? "was cancelled" : "isn't done"}`,
    omitted: {
      children: (count) =>
        plural(count, {
          one: "1 more subtask isn't finished (not listed)",
          other: "# more subtasks aren't finished (not listed)",
        }),
      blockers: (count) =>
        plural(count, {
          one: "1 more blocker isn't cleared (not listed)",
          other: "# more blockers aren't cleared (not listed)",
        }),
      dependencies: (count) =>
        plural(count, {
          one: "1 more dependency isn't done (not listed)",
          other: "# more dependencies aren't done (not listed)",
        }),
    },
    verificationRequired: "This task has to be reviewed first",
    stateInvalid: "It can't be completed from its current status",
    unmet: "Some completion conditions aren't met",
    separator: "; ",
  },
};
