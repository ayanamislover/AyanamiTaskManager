import { createElement } from "react";
import type { Messages } from "../types.js";
import { plural } from "../plural.js";
import type { mobileSync as zh } from "../zh-CN/mobile-sync.js";

export const mobileSync: Messages<typeof zh> = {
  title: "Phone sync",
  lamp: { off: "Off", error: "Error", ok: "Connected", connecting: "Connecting" },
  unknownReason: "Unknown reason",
  // 没有码的原因是同步服务的诊断原话，放进 data-diagnostic 详情区，不翻译（ADR-018 第 4 节）。
  syncError: (reason, diagnostic) =>
    diagnostic
      ? createElement(
          "span",
          null,
          "Sync error: ",
          createElement("code", { "data-diagnostic": "" }, reason),
        )
      : `Sync error: ${reason}`,
  intro:
    "Like RustDesk, phone sync uses your own relay server; ATM has none built in. Host atm-relay yourself or use a compatible app-data service. Content is end-to-end encrypted, so the relay only sees ciphertext.",
  hostWithoutSync: "This ATM host doesn't have phone sync (standalone daemon or older version).",
  loadFailed: "Couldn't read the sync status, so it can't be shown or changed.",
  plaintextSecrets:
    "Development mode: the relay token and pairing key are stored in plain text in the data folder (the standalone daemon has no system encryption). For everyday use, set up sync in the desktop app.",
  facts: {
    relay: "Relay",
    lastSync: "Last sync",
    pendingCommands: "Pending commands",
    polling: "Polling",
    relayUnset: "Not set",
  },
  polling: {
    never: "Not connected yet",
    longPoll: "Long polling (changes arrive instantly)",
    interval: "Interval polling (every 4 seconds)",
  },
  latencyUnknown: "Unknown",
  relative: {
    never: "Never",
    justNow: "Just now",
    minutes: (count) => plural(count, { one: "# minute ago", other: "# minutes ago" }),
    hours: (count) => plural(count, { one: "# hour ago", other: "# hours ago" }),
  },
  relayTest: {
    failed: (reason) => `Connection failed: ${reason}`,
    noResponse: "The relay didn't respond",
    ok: "Connected",
    latency: (latency) => `Latency ${latency}`,
    longPoll: "Long polling supported",
    noLongPoll: "No long polling; will poll every 4 seconds",
  },
  actions: {
    edit: "Connection settings",
    disable: "Turn off sync",
    reset: "Reset pairing",
    pair: "Add phone",
    test: "Test connection",
    testing: "Testing",
    enable: "Save and turn on",
    save: "Save",
  },
  notify: {
    enabled: "Phone sync turned on",
    saved: "Connection settings saved",
    disabled: "Phone sync turned off",
    reset: "Pairing reset. Paired phones need to scan again",
  },
  confirmReset: {
    title: "Reset pairing",
    message:
      "This switches to a new pairing key and deletes the data this computer wrote to the relay. All paired phones stop working and need to scan again.",
    confirm: "Reset pairing",
  },
  devices: {
    title: "Paired devices",
    kind: { android: "Android phone", windows: "Windows PC", other: "Other device" },
    row: (kind, seen) => `${kind} · last seen ${seen}`,
    online: "Online",
    offline: "Offline",
    empty: 'No phones paired yet. Click "Add phone" and scan with the ATM phone app.',
  },
  form: {
    relayUrl: "Relay address",
    appId: "App ID",
    token: "Relay token",
    tokenSaved: "Saved · enter a new one to replace it",
    tokenPlaceholder: "Token issued by the relay",
    deviceName: "Device name",
    deviceNamePlaceholder: "e.g. Study PC",
  },
  problems: {
    relayMissing: "Enter the relay address",
    relayInvalid: "The relay address isn't a valid URL",
    relayInsecure:
      "The relay address must use https:// (http://127.0.0.1 is fine for local testing)",
    appId: "The app ID can only use lowercase letters, digits, - and _",
    tokenMissing: "Enter the relay token",
    deviceNameMissing: "Enter a device name",
    deviceNameTooLong: "The device name can be at most 64 characters",
  },
  pairing: {
    title: "Add phone",
    failed: (message) => `Couldn't generate a pairing code: ${message}`,
    hidden: "Pairing code hidden",
    hiddenHint:
      "The pairing code is shown for 2 minutes only. If you haven't scanned it yet, generate it again.",
    showAgain: "Show again",
    qrLabel: "Phone sync pairing QR code",
    stepOpen: 'Open ATM on your phone and tap "Scan to pair".',
    stepScan:
      "Scan the QR code on the left. If you can't, copy the pairing code below and paste it on the phone.",
    codeAria: "Pairing code",
    copy: "Copy pairing code",
    copied: "Pairing code copied. Clear the clipboard after pasting it on the phone",
    countdown: (time) => `Hides in ${time}`,
    secretWarning:
      "The pairing code contains the relay token and encryption key. Show it only to your own phone.",
    done: "Done",
  },
  copyFailed: (message) => `Couldn't copy: ${message}`,
};
