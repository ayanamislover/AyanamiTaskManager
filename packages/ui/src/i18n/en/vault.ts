import type { Messages } from "../types.js";
import type { vault as zh } from "../zh-CN/vault.js";

export const vault: Messages<typeof zh> = {
  title: "Secret vault",
  syncing: "Syncing",
  hostWithout: "This ATM host doesn't have a secret vault.",
  loadFailed: "Couldn't read the secret vault, so it can't be shown.",
  unavailable: "The secret vault isn't available right now",
  unavailableTip:
    "Secrets open only for this Windows account on this computer. After reinstalling Windows or switching accounts, enter them again from the copy you keep elsewhere. The vault never falls back to plain text, and nothing changes until it's fixed.",
  tabs: { items: "Secrets", access: "Project access" },
  editor: {
    create: "New secret",
    edit: "Edit secret",
    tip: "Values are encrypted and kept on this computer. With computer sync on, they're encrypted once more and sent to your other computer, which decrypts them and stores them under its own key.",
    name: "Name",
    namePlaceholder: "e.g. OPENAI_API_KEY",
    value: "Value",
    unchanged: "Leave empty to keep the current value",
    save: "Save",
    saving: "Saving",
  },
  groups: {
    label: "Group",
    all: "All",
    none: "Ungrouped",
    create: "New group…",
    name: "Group name",
    move: "Move to group",
    moveHere: "Move",
    rename: (group) => `Rename "${group}"`,
    renameConfirm: "Rename",
    dissolve: (group) => `Ungroup "${group}"`,
    dissolveText: (count) =>
      count === 1
        ? "Its secret becomes ungrouped. Nothing is deleted, and projects that can use it still can."
        : `Its ${count} secrets become ungrouped. Nothing is deleted, and projects that can use them still can.`,
    dissolveConfirm: "Ungroup",
  },
  items: {
    empty: "No secrets yet",
    emptyText: "Create one here, or let an agent save its own with atm secret set.",
    noMatch: "No matching secrets",
    search: "Search secrets",
    selectAll: "Select all listed secrets",
    selected: (count) => `${count} selected`,
    clear: "Clear selection",
    synced: "Synced",
    pending: "Waiting to upload",
    local: "This computer only",
    from: (machine) => `From ${machine}`,
    file: "File",
    show: (name) => `Show ${name}`,
    hide: (name) => `Hide ${name}`,
    copy: (name) => `Copy ${name}`,
    edit: (name) => `Edit ${name}`,
    remove: (name) => `Delete ${name}`,
  },
  confirmRemove: {
    title: "Delete secret",
    message: (name) =>
      `Delete "${name}"? With sync on, it's deleted on your other computer too. The old value stays in this computer's history.`,
    confirm: "Delete",
  },
  access: {
    title: "Projects with access",
    tip: "When this is on, agents in the project can run commands with the chosen secrets without asking each time, until you turn it off. Every use is recorded. Values are masked in the output, but that can't stop deliberate reading, so turn it on only for projects you trust.",
    toggle: (project) => `Let ${project} use secrets`,
    change: (project) => `Choose the secrets ${project} can use`,
    scope: ({ scope, groups, itemIds }) => {
      if (scope === "ALL") return "All";
      if (!groups.length) return `${itemIds.length} selected`;
      const whole = groups.length === 1 ? "1 group" : `${groups.length} groups`;
      return itemIds.length ? `${whole} + ${itemIds.length}` : whole;
    },
    empty: "No projects yet",
  },
  scope: {
    title: (project) => `Secrets ${project} can use`,
    aria: "Scope",
    choices: { ALL: "All", SELECTED: "Only selected" },
    allText: (count) =>
      count === 1
        ? "The 1 secret here now, and any you add later."
        : `The ${count} secrets here now, and any you add later.`,
    wholeGroup: (group) => `Whole group: ${group}`,
    later: "Includes secrets added later",
    allow: "Allow",
    save: "Save",
  },
  notify: {
    allowed: "Access allowed",
    revoked: "Access turned off",
    saved: "Saved",
    removed: "Deleted",
    moved: (group) => `Moved to "${group}"`,
    ungrouped: "Removed from the group",
    copied: (seconds) => `Copied. It clears from the clipboard in ${seconds} seconds`,
  },
};
