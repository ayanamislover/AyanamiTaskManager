import type { Messages } from "../types.js";
import { plural } from "../plural.js";
import type { data as zh } from "../zh-CN/data.js";

export const data: Messages<typeof zh> = {
  knowledgeBackup: {
    title: "Knowledge base backups",
    hint: "Backups include the local shared knowledge base. Restoring replaces only the knowledge base and works whether or not the projects still exist.",
    create: "Back up now",
    creating: "Backing up…",
    created: "Backup created and verified",
    restored: "Knowledge base restored from backup",
    rowTitle: (store, reason, kb) => `${store ? "Full backup · " : ""}${reason} · ${kb} KB`,
    manual: "Manual backup",
    verified: "Verified",
    unverified: "Not verified",
    restore: "Restore",
    confirmRestore: {
      title: "Restore knowledge base",
      message:
        "The current knowledge base is backed up first, then replaced with the selected snapshot. Continue?",
      confirm: "Restore",
    },
    showAll: "Show all backups",
    loadMore: "Load more backups",
    emptyTitle: "No knowledge base backups",
    emptyText: "Your first manual backup will appear here.",
    legacy: {
      title: "2.x knowledge base backups",
      hint: "Read-only backups left by the old version. Importing merges them into the knowledge base and leaves existing entries unchanged.",
      rowTitle: (reason, kb) => `${reason} · ${kb} KB`,
      fallbackReason: "2.x backup",
      merge: "Merge into knowledge base",
      confirmTitle: "Import 2.x knowledge base backup",
      confirmMessage: (fresh, existing) =>
        `${plural(fresh, { one: "Adds # entry", other: "Adds # entries" })}. ${plural(existing, {
          one: "# entry is already in the knowledge base and stays unchanged",
          other: "# entries are already in the knowledge base and stay unchanged",
        })}. Continue?`,
      confirm: "Import",
      merged: (inserted, skipped) => `Knowledge base merged: ${inserted} added, ${skipped} skipped`,
    },
  },
};
