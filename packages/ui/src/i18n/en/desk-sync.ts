import { plural } from "../plural.js";
import type { Messages } from "../types.js";
import type { deskSync as zh } from "../zh-CN/desk-sync.js";

const changes = (count: number) => plural(count, { one: "# change", other: "# changes" });

export const deskSync: Messages<typeof zh> = {
  title: "Multiple computers",
  lamp: {
    off: "Off",
    waiting: "Waiting",
    ok: "Connected",
    away: "Other computer offline",
    connecting: "Connecting",
    error: "Error",
    paused: "Paused",
  },
  hostWithout: "This ATM host doesn't have computer sync.",
  loadFailed: "Couldn't read the sync status, so it can't be shown or changed.",
  connect: {
    title: "Connect to your Mac",
    tip: 'On the Mac, open Settings, Multiple computers, and click "Let another computer connect". It shows an address and a code. Projects on this computer go to the Mac; projects already on the Mac stay there only.',
    address: "Address shown on the Mac",
    addressPlaceholder: "mac-mini.local",
    code: "Code shown on the Mac",
    codePlaceholder: "XXXXX-XXXXX-XXXXX-XXXXX",
    missing: "Enter the address and the code first",
  },
  host: {
    intro: "Work on the same tasks with your Windows computer",
    tip: "Projects on that computer come here; projects already on this one stay here only. Both computers must be on the same network, and ATM has to keep running here.",
    fill: "On your other computer, enter the address and code under Settings, Multiple computers",
    address: "Address",
    otherAddresses: (addresses) => `If that doesn't connect, use ${addresses}`,
    code: "Code",
    copy: "Copy",
    copyAddress: "Copy address",
    copyCode: "Copy code",
    copiedAddress: "Address copied",
    copiedCode: "Code copied",
  },
  setup: {
    summary: "Use your own relay instead",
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
  },
  actions: {
    connect: "Connect",
    connecting: "Connecting",
    host: "Let another computer connect",
    hosting: "Getting ready",
    stop: "Stop",
    showCode: "Show address and code",
    hideCode: "Hide address and code",
    address: "Change address",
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
    peer: "Other computer",
    noPeer: "Hasn't joined yet",
    link: "Connection",
    lastSeen: "Last seen",
    notSeen: "Not connected yet",
    lastSync: "Last sync",
    pending: "Waiting changes",
  },
  link: {
    host: "Home network · this one hosts",
    lan: (address) => `Home network · ${address}`,
    relay: "Your own relay",
  },
  nameSeparator: ", ",
  otherComputer: "the other computer",
  delivery: {
    delivered: (name) => `All changes have reached ${name}. You can turn this computer off`,
    sending: (name, count) => `Sending ${changes(count)} to ${name}`,
    waiting: (name, count) =>
      `${changes(count)} still to send. They go out when ${name} is back online`,
    away: (name) => `Can't reach ${name} right now`,
    awayTip:
      "This is normal while it's off, ATM isn't running there, or it's on another network. Sync picks up again by itself. If its address changed, click \"Change address\".",
    uploaded: "All changes are uploaded. You can turn this computer off",
    uploading: (count) => `${changes(count)} still to upload`,
  },
  pendingTip:
    "Changes received but not usable yet (for example, both computers used the same number in a project and one side's change has to arrive first). Later syncs handle them automatically.",
  site: (site) => `Computer #${site}`,
  result: {
    ok: (uploaded, received) => `${uploaded} up · ${received} down`,
    failed: "Failed",
    none: "Not synced yet",
  },
  roundFailed: (reason) => `The last sync failed: ${reason}`,
  quotaFull: "Cloud storage is full, so changes from this computer can't be uploaded",
  quotaFullTip: 'Clear old data on the relay or add space, then click "Sync now".',
  cloudNearFull: (percent: number) =>
    `Cloud storage is ${percent}% full and nearing the relay's limit`,
  cloudAtLimit:
    "Cloud storage is full: it has reached the relay's limit, so new changes won't upload",
  cloudNearFullTip:
    "Computer sync doesn't clean up old records in the cloud yet, so usage only grows. Raise ATM_RELAY_MAX_DOCUMENTS (documents) or ATM_RELAY_MAX_APP_BYTES (bytes) in the relay's relay.env and recreate the relay. Once it's full, neither the computers nor the phone can upload.",
  credentialsMissing:
    "This computer is in a sync space, but its sync key is missing, so it can't sync",
  credentialsMissingTip:
    "Usually a full backup taken while sync was on was restored without its key file. Leave sync, then connect again; local data stays as it is.",
  paused: "The database was changed outside ATM, so uploads are paused",
  pausedTip:
    '"Resume sync" sends what this computer has now as new changes. Where the other computer changed the same thing, the newer version wins and the other is kept in the conflict records.',
  projects: {
    title: "Synced projects",
    empty: "No projects are syncing yet",
    kb: "Knowledge base",
    vault: "Secret vault",
    vaultState: (items) => `Syncing · ${items}`,
    state: { ACTIVE: "Syncing", DETACHED: "Local only", LEFT: "Left" },
  },
  skipped: {
    title: "These aren't synced; each computer keeps its own:",
    reason: {
      SAME_ID_LOCAL: "This computer already has this project",
      SAME_CODE_OTHER_ID:
        "Each computer has its own project with this code. If you don't need the one here, permanently delete it and the other one joins by itself",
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
  editAddress: {
    title: "Change address",
    label: "Address the Mac shows now",
    confirm: "Save",
  },
  confirmLeave: {
    title: "Leave sync",
    message:
      "This computer stops sending and receiving changes; its data stays as it is. You can connect again later.",
    hostMessage:
      "The other computer can no longer connect here. Data on both computers stays as it is. You can turn this on again later; it will show a new code.",
    confirm: "Leave sync",
  },
  confirmStop: {
    title: "Stop waiting",
    message:
      "The current code stops working. You can turn this on again later; it will show a new code.",
    confirm: "Stop",
  },
  notify: {
    connected: "Connected",
    addressChanged: "Address updated",
    stopped: "Stopped waiting",
    enabled: "Computer sync turned on",
    joined: "Joined sync",
    left: "Left sync",
    synced: "Sync finished",
    resumed: "Sync resumed",
  },
  copyFailed: (message) => `Couldn't copy: ${message}`,
};
