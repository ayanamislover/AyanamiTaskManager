import { createElement } from "react";
import type { Messages } from "../types.js";
import { plural } from "../plural.js";
import type { data as zh } from "../zh-CN/data.js";

/** 主句 + 诊断原话：原话放进 `data-diagnostic`，不翻译（ADR-018 第 4 节）。 */
function withDiagnostic(lead: string, detail: string) {
  return createElement(
    "span",
    null,
    lead,
    createElement("code", { "data-diagnostic": "" }, detail),
  );
}

export const data: Messages<typeof zh> = {
  backup: {
    rowTitle: (store, reason, kb) => `${store ? "Full backup · " : ""}${reason} · ${kb} KB`,
    verified: "Verified",
    unverified: "Not verified",
    create: "Back up now",
    restore: "Restore",
    emptyText: "Your first manual backup will appear here.",
  },
  knowledgeBackup: {
    title: "Knowledge base backups",
    hint: "Backups include the local shared knowledge base. Restoring replaces only the knowledge base and works whether or not the projects still exist.",
    creating: "Backing up…",
    created: "Backup created and verified",
    restored: "Knowledge base restored from backup",
    confirmRestore: {
      title: "Restore knowledge base",
      message:
        "The current knowledge base is backed up first, then replaced with the selected snapshot. Continue?",
    },
    showAll: "Show all backups",
    loadMore: "Load more backups",
    emptyTitle: "No knowledge base backups",
  },
  projectData: {
    title: "Backup, restore and data exchange",
    backups: "Project backups",
    backupsHint:
      "Creates a consistent snapshot with SQLite Online Backup and verifies its SHA-256.",
    created: "Project backup created and verified",
    restored: "Project restored from backup",
    confirmRestore: {
      title: "Restore project",
      message:
        "The current project is backed up first, then its data is replaced with the selected snapshot. Continue?",
    },
    emptyTitle: "No project backups",
    export: {
      title: "Export project",
      hint: ".aytproj contains a consistent database snapshot and a checksum manifest. JSON and CSV are for read-only inspection.",
      aytproj: "Export .aytproj",
      json: "Export JSON",
      csv: "Export CSV",
      done: (path) => `Exported: ${path}`,
    },
    packages: {
      title: "Import project package",
      hint: ".aytproj files in the exports folder are imported as new projects. Existing projects are not affected.",
      packageSub: (time, kb) => `${time} · ${kb} KB`,
      preview: "Preview",
      emptyTitle: "No project packages to import",
      emptyText:
        "Exported .aytproj files go in the exports folder of the data folder and show up here.",
      summary: (code, name, tasks, attachments) =>
        `${code} · ${name}${
          tasks === null ? "" : ` · ${plural(tasks, { one: "# task", other: "# tasks" })}`
        } · ${plural(attachments, { one: "# attachment", other: "# attachments" })}`,
      codeTaken: (code) => `Project code ${code} is taken, so a free code was filled in.`,
      code: "Project code after import",
      apply: "Import as new project",
      imported: (code) => `Imported as new project ${code}`,
    },
    agentTask: {
      title: "Import an old agenttask.md",
      file: "Choose a Markdown file",
      preview: "Preview",
      apply: "Import",
      alreadyImported: "Already imported",
      notifyAlready: "This file was already imported",
      imported: "Old task ledger imported",
      summary: (objectives, milestones, tasks, records) =>
        `${plural(objectives, { one: "# objective", other: "# objectives" })} · ${plural(
          milestones,
          { one: "# milestone", other: "# milestones" },
        )} · ${plural(tasks, { one: "# task", other: "# tasks" })} · ${plural(records, {
          one: "# reference record",
          other: "# reference records",
        })}`,
      warning: (text) => `Note: ${text}`,
    },
  },
  legacyData: {
    title: "The 2.x data needs converting first",
    description:
      "This computer only has 2.x data, which this version can't convert. The old data is untouched. Agents can't connect until it's converted.",
    convert: (version) => `Convert with ATM ${version}`,
    stepInstall: (version) =>
      `Download the ATM ${version} installer and run it. It closes this ATM first.`,
    stepOpen: (version) =>
      `Open ATM ${version} and wait for the conversion to finish and your projects to appear.`,
    stepUpgrade: "Install this version again.",
    copyLabel: "Download link",
    copy: "Copy download link",
    dataDir: "Old data folder",
  },
  damaged: {
    title: "The database can't be read and needs restoring from a backup",
    description:
      "ATM couldn't open the 3.0 database this time. To avoid losing data, ATM didn't touch it or create an empty one. Agents can't connect until it's restored.",
    restore: "Restore from backup",
    stepQuit:
      'Choose "Quit" from the tray menu to close ATM. ATM can\'t be running during the restore.',
    stepQuitMac: "Quit ATM from its icon in the menu bar. ATM can't be running during the restore.",
    stepRun: {
      beforeMac:
        "Open Terminal and run the command below. It picks the most recent usable full backup; enter the backup ID it shows to confirm and start the restore. The current database is moved as a whole into ",
      before:
        'Open PowerShell (search "PowerShell" in the Start menu) and run the command below. It picks the most recent usable full backup; enter the backup ID it shows to confirm and start the restore. The current database is moved as a whole into ',
      after: " and is not deleted. Changes made after the backup won't come back.",
    },
    stepReopen: "Open ATM again when the restore finishes.",
    copyLabel: "Restore command",
    copy: "Copy restore command",
    hint: {
      before: "If the command reports no usable backup, add ",
      middle:
        " to the end of the command to see what's wrong with each backup. To use another backup from the list below, add ",
      after: " and its ID.",
    },
    dataDir: "Data folder",
    generation: "Data version",
    backups: "Full backups",
    listFailed: (detail) => withDiagnostic("Couldn't list the backups: ", detail),
    noBackupsTitle: "No full backups found",
    noBackupsText:
      "There are no full backups in the backups folder of the data folder, so the restore command has nothing to use. Don't delete the data folder; you can copy the whole folder somewhere safe first.",
    id: "ID",
    chosen: "Used by the restore command by default",
    usable: "Usable",
    unusable: "Unusable",
  },
  deletedRecovery: {
    aria: "Restore deleted projects from past backups",
    title: "Restore deleted projects from past backups",
    hint: "Imported as new projects without overwriting existing ones",
    noBackups: "No full backups",
    noProjects: "This backup has no deleted projects",
    importedAs: (code) => ` · imported as ${code}`,
    codeTaken: " · code taken",
    apply: "Import as new project",
    imported: (code) => `Imported from a past backup as new project ${code}`,
    prompt: {
      title: (name) => `Bring back ${name}`,
      label: (code) => `The original code ${code} is taken. Enter a new code`,
      confirm: "Continue",
    },
    confirm: {
      title: "Import project from an old backup",
      message: (name, code) =>
        `Imports ${name} as new project ${code} without overwriting existing projects.`,
      confirm: "Import new project",
    },
  },
};
