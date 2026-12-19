import type { Messages } from "../types.js";
import type { vault as zh } from "../zh-CN/vault.js";

export const vault: Messages<typeof zh> = {
  title: "Secret vault",
  syncing: "Syncing",
  hostWithout: "This ATM host doesn't have a secret vault.",
  loadFailed: "Couldn't read the secret vault, so it can't be shown.",
  unavailable: "The secret vault isn't available right now",
  unavailableTip:
    "Windows data protection or this computer's key isn't working (for example, after switching Windows accounts). The vault never falls back to plain text, and nothing changes until it's fixed.",
  create: {
    title: "New",
    tip: "Values are encrypted and kept on this computer. With computer sync on, they're encrypted once more and sent to your other computer, which decrypts them and stores them under its own key.",
    name: "Name",
    namePlaceholder: "e.g. OPENAI_API_KEY",
    value: "Value",
    save: "Save",
    saving: "Saving",
    missing: "Enter a name and a value first",
  },
  items: {
    title: "Items",
    empty: "No items yet",
    synced: "Synced",
    pending: "Waiting to upload",
    local: "This computer only",
    from: (machine) => `From ${machine}`,
    kind: { env: "Environment variable", file: "File" },
    show: (name) => `Show ${name}`,
    hide: (name) => `Hide ${name}`,
    copy: (name) => `Copy ${name}`,
    remove: (name) => `Delete ${name}`,
  },
  confirmRemove: {
    title: "Delete item",
    message: (name) =>
      `Delete "${name}"? With sync on, it's deleted on your other computer too. The old value stays in this computer's history.`,
    confirm: "Delete",
  },
  notify: {
    created: "Saved",
    removed: "Deleted",
    copied: (seconds) => `Copied. It clears from the clipboard in ${seconds} seconds`,
  },
};
