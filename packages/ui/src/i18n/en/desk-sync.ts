import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { deskSync as zh } from "../zh-CN/desk-sync.js";

export const deskSync: Messages<typeof zh> = {
  title: "Multiple computers",
  lamp: { off: "Off", ok: "Connected", connecting: "Connecting", error: "Error", paused: "Paused" },
  hostWithout: "This ATM host doesn't have computer sync.",
  loadFailed: "Couldn't read the sync status, so it can't be shown or changed.",
  setup: {
    enableTitle: "Turn on sync",
    enableTip:
      "Creates a sync space on this computer and uploads your projects. Then give the pairing code to your other computer. Uses the relay saved under Phone sync.",
    relayMissing: "Save a relay address and token under Phone sync first",
    joinTitle: "Join",
    joinTip:
      'On the computer that already syncs, click "Get pairing code", copy it, and paste it here. Projects already on this computer stay local.',
    codeLabel: "Pairing code",
    codePlaceholder: "atmd1:…",
    codeMissing: "Paste a pairing code first",
    left: "This computer left sync before and can't rejoin yet",
  },
  actions: {
    enable: "Turn on sync",
    enabling: "Turning on",
    join: "Join",
    joining: "Joining",
    syncNow: "Sync now",
    syncing: "Syncing",
    pairing: "Get pairing code",
    leave: "Leave sync",
    resume: "Resume sync",
    resuming: "Resuming",
  },
  facts: {
    machine: "This computer",
    lastSync: "Last sync",
    result: "Result",
    pending: "Waiting changes",
  },
  pendingTip:
    "Changes not uploaded yet, plus changes received but not usable yet (for example, both computers used the same number in a project and one side's change has to arrive first). Later syncs handle them automatically.",
  site: (site) => `Computer #${site}`,
  result: {
    ok: (uploaded, received) => `OK · ${uploaded} up · ${received} down`,
    failed: "Failed",
    none: "Not synced yet",
  },
  roundFailed: (reason) => `The last sync failed: ${reason}`,
  quotaFull: "Cloud storage is full, so changes from this computer can't be uploaded",
  quotaFullTip: 'Clear old data on the relay or add space, then click "Sync now".',
  credentialsMissing:
    "This computer is in a sync space, but its sync key is missing, so it can't sync",
  credentialsMissingTip:
    "Usually a full backup taken while sync was on was restored without its key file. You can leave sync; local data stays as it is.",
  paused: "The database was changed outside ATM, so uploads are paused",
  pausedTip:
    'Something changed the database directly, bypassing ATM. Outside changes are not synced: "Resume sync" restores the items changed while paused to the synced version and turns uploads back on. The originals are saved in this computer\'s conflict records, so they can be recovered.',
  projects: {
    title: "Synced projects",
    empty: "No projects are syncing yet",
    kb: "Knowledge base",
    state: { ACTIVE: "Syncing", DETACHED: "Local only", LEFT: "Left" },
  },
  skipped: {
    title: "These stay on this computer only and didn't join sync:",
    reason: {
      SAME_ID_LOCAL: "This computer already has this project",
      SAME_CODE_OTHER_ID: "Another project here uses the same code",
      KB_NOT_EMPTY: "This computer's knowledge base isn't empty",
    },
  },
  pairing: {
    label: "Pairing code",
    copy: "Copy",
    copied: "Pairing code copied. Clear the clipboard after pasting it on the other computer",
    regenerate: "Get a new one",
    countdown: (time) => `Hides in ${time}`,
    tip: "The pairing code contains the relay token and the sync key. Use it only on your own computers. It's valid for 24 hours.",
  },
  confirmLeave: {
    title: "Leave sync",
    message:
      "This computer stops sending and receiving changes; its local data stays as it is. In this version, a computer that leaves can't rejoin the same sync space yet.",
    confirm: "Leave sync",
  },
  notify: {
    enabled: "Computer sync turned on",
    joined: "Joined sync",
    left: "Left sync",
    synced: "Sync finished",
    resumed: "Sync resumed",
    resumedRestored: (count) =>
      plural(count, {
        one: "Sync resumed. # change made while paused wasn't synced; it was restored to the synced version, and the original is in this computer's conflict records",
        other:
          "Sync resumed. # changes made while paused weren't synced; they were restored to the synced version, and the originals are in this computer's conflict records",
      }),
  },
  copyFailed: (message) => `Couldn't copy: ${message}`,
};
