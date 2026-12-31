import { issuesOf, type ErrorInfo, type ErrorText, type ErrorTexts } from "../error-info.js";
import type { Messages } from "../types.js";
import type { errors as zh } from "../zh-CN/errors.js";

const invalidField = (field: string) => `Invalid value: ${field}`;

/**
 * 带 `FIELD_*` 子码的字段（服务端的 API 字段名）→ 界面上的叫法，与知识库编辑器、临时任务、记录的字段名一致。
 * 不在表里的照原样显示字段名。
 */
const fieldLabels: Record<string, string> = {
  title: "Title",
  slug: "Slug",
  summary: "Summary",
  use_when: "Use when",
  tags: "Tags",
  applies_to: "Applies to",
  aliases: "Aliases",
  body_markdown: "Markdown body",
  source_refs: "Sources",
  note: "Note",
};
const fieldLabel = (field: string) => fieldLabels[field] ?? field;

/**
 * 通用码的子码（`error.reason`，ADR-018 第 3 节第 5 条）→ 英文。子码在 Rust 的构造点写下，只经 `ui-bridge`
 * 到界面；`ui-bridge/tests/i18n.rs` 核对每个子码都在这里。带字段的几条用逐项问题里的字段名。
 */
export const reasonTexts: Record<string, string | ((field: string) => string)> = {
  NON_JSON_RESPONSE: "ATM sent a response that couldn't be read. Try again.",
  RESERVED_TOPIC: "That record topic is reserved for ATM's own review dispatch.",
  SESSION_TIMEOUT_RANGE: "Session timeout must be a whole number from 1 to 1440 minutes.",
  PROJECT_ORDER_INVALID: "The project order couldn't be saved. Refresh and try again.",
  PROJECT_NAME_LENGTH: "Project name must be 1–200 characters.",
  PROJECT_DESCRIPTION_TOO_LONG: "Project description can be at most 5000 characters.",
  PROJECT_PATH_REQUIRED: "Choose a project folder.",
  PURGE_CONFIRM_MISMATCH: "Type the full project code to confirm permanent deletion.",
  PURGE_NOT_IN_TRASH: "Only projects in the Trash can be deleted permanently.",
  PURGE_DISPATCH_ACTIVE: "This project still has running or queued dispatches. Stop them first.",
  PURGE_SYNC_ENABLED: "Turn off phone sync before deleting the project permanently.",
  PURGE_VAULT_RUN_ACTIVE:
    "This project still has authorized commands running. Cancel them before deleting the project permanently.",
  VAULT_NOT_CONFIGURED: "The secret vault isn't available in this copy of ATM.",
  VAULT_DPAPI_UNAVAILABLE:
    "Windows data protection isn't working right now, so the secret vault is turned off. Nothing was changed.",
  VAULT_KEYRING_UNSEALABLE:
    "This Windows account can't open the secret vault's key. It may have been created by another account or computer.",
  VAULT_KEYRING_CORRUPT: "The secret vault's key file is damaged. Nothing was changed.",
  VAULT_KEYRING_UNREADABLE: "The secret vault's key file can't be read. Nothing was changed.",
  VAULT_KEY_MISSING:
    "The key that protects these secrets isn't on this computer. Nothing was changed.",
  VAULT_KEYRING_WRITE_FAILED: "The secret vault's key couldn't be saved. Nothing was changed.",
  VAULT_RANDOM_FAILED: "Windows couldn't supply random numbers. Nothing was changed.",
  VAULT_STORE_FAILED: "The secret vault couldn't be saved. Nothing was changed.",
  VAULT_DECRYPT_FAILED: "A stored secret couldn't be decrypted. Nothing was changed.",
  NO_SUCH_SECRET: "The vault has no text item with that name.",
  SECRET_COUNT: "Name between 1 and 32 secrets at a time.",
  NOT_TEXT: "This item isn't text, so it can't be copied.",
  VAULT_INVARIANT: "The secret vault failed an internal check, so the change was undone.",
  PURGE_DESK_SYNCED:
    "This project is still syncing between computers and can't be deleted permanently. To delete it, leave computer sync on both computers first, then connect them again.",
  SYNC_OFF: "Computer sync is off, so there's no other computer to hand this to.",
  PROJECT_LOCAL_ONLY:
    "This project stays on this computer and isn't synced, so the other one can't see it.",
  ASSIGNED: "This task belongs to another computer. Bring it to this one first.",
  REMOTE_CLAIM: "A session on another computer still holds this task.",
  SYNCED_PROJECT_UNBOUND:
    "This folder may belong to a project synced from another computer. Open it with that project's code.",
  RENUMBERED:
    "This number was moved to another item when computers merged. Pick one of the listed items and use its number.",
  SUFFIX:
    "More than one item ends with that suffix. Pick one of the listed items and use its number.",
  PROJECT_CODE:
    "This number could belong to two projects. Pick one of the listed items, or name the project.",
  NUMBER_RANGE_EXHAUSTED:
    "This computer has used up its numbers in this project. Create the item on another computer in the space.",
  RESERVED_FOR_SYNC: "This project code is reserved by cross-device sync. Choose a different code.",
  SYNC_FLUSH_ORDER: "Something went wrong inside ATM, and the change was not saved. Try again.",
  SLUG_SYNCED:
    "Knowledge sync is on, so a slug can't change. Create an entry with the new slug, then archive the old one.",
  PURGE_BACKUP_FAILED:
    "The backup before the deletion couldn't be made, so the project was not deleted.",
  PURGE_CLEANUP_PENDING:
    "The project was deleted. Its files will be cleaned up the next time ATM starts.",
  PACKAGE_CODE_INVALID:
    "The project code in this package isn't valid. Enter a different code for the import.",
  BACKUP_TOO_MANY_PROJECTS:
    "This backup has more than 200 projects. Use the data repair tool instead.",
  PROJECT_CODE_FORMAT:
    "A project code must start with an uppercase letter and use 2–12 uppercase letters, digits, or hyphens.",
  EXCHANGE_SOURCE_NOT_FOUND: "The file to import or export wasn't found.",
  EXPORT_FILE_MISSING: "That file is no longer in the export folder.",
  PACKAGE_FROM_2X:
    "This package was exported by 2.x, which this version can't read. Import it with ATM 3.5.0, then export it again from there.",
  KNOWLEDGE_ARCHIVED: "Archived entries can't be edited. Restore the entry first.",
  FIELD_REQUIRED: (field) => `Missing value: ${fieldLabel(field)}`,
  FIELD_TOO_LONG: (field) => `Too long: ${fieldLabel(field)}`,
  FIELD_TOO_MANY: (field) => `Too many items: ${fieldLabel(field)}`,
  DATE_FORMAT: "Dates must use the YYYY-MM-DD format.",
  TITLE_LENGTH: "Title must be 1–400 characters.",
  PERCENT_RANGE: "Progress must be between 0 and 100.",
  PAIRING_NEEDS_RELAY: "Save the relay address and token before generating a pairing code.",
  SECRET_STORE_UNAVAILABLE:
    "This computer can't encrypt sync keys right now. ATM never writes them to disk in plain text, so they can't be saved. Restart the computer and try again.",
  DPAPI_FAILED: "The sync key couldn't be encrypted, so it wasn't saved.",
  SECRET_STORE_WRITE_FAILED: "The sync key couldn't be saved.",
  SECRET_STORE_UNREADABLE:
    "The sync key file couldn't be read, so it was left untouched to keep the keys already in it (including the other sync's). Check secrets.dpapi.json in the data folder's sync folder.",
  RELAY_URL_INSECURE:
    "The relay address must use https. Only local debugging addresses (127.0.0.1 / localhost) may use http.",
  APP_ID_FORMAT: "The app ID can only use lowercase letters, digits, - and _ (2–32 characters).",
  DEVICE_NAME_LENGTH: "Device name must be 1–64 characters.",
  TOKEN_FORMAT: "The token must be at least 8 characters, with no spaces.",
};

/** 逐项问题的种类（Rust `ProblemKind`，snake_case）→ 括号里的说明。 */
const problemTexts: Record<string, string> = {
  missing: "required",
  enum: "not one of the allowed values",
  too_long: "too long",
  too_short: "too short",
  too_many: "too many items",
  too_few: "too few items",
  pattern: "wrong format",
  duplicate: "duplicated",
  empty: "empty",
  conflict: "conflicts with another value",
  unknown: "not recognized",
  unused: "not used here",
};

function detail(e: ErrorInfo, key: string): string | null {
  const value = e.details?.[key];
  return typeof value === "string" && value ? value : null;
}

function byReason(e: ErrorInfo): string | null {
  const entry = e.reason ? reasonTexts[e.reason] : undefined;
  if (entry === undefined) return null;
  if (typeof entry === "string") return entry;
  return entry(issuesOf(e.details)[0]?.path ?? "value");
}

/** 固定的一句；服务端给了子码时以子码为准。 */
const say =
  (text: string): ErrorText =>
  (e) =>
    byReason(e) ?? text;

/** `INVALID_ARGUMENT` / `VALIDATION_ERROR`：子码，其次是第一个逐项问题的字段与种类。 */
const invalid: ErrorText = (e) => {
  const reason = byReason(e);
  if (reason) return reason;
  const issue = issuesOf(e.details)[0];
  if (!issue) return "Some of the values aren't valid.";
  const kind = issue.problem ? problemTexts[issue.problem] : undefined;
  return kind ? `${invalidField(issue.path)} (${kind})` : invalidField(issue.path);
};

/** `NOT_FOUND` 按 `details.entity` 说出是哪类对象。 */
const missingEntity: Record<string, string> = {
  KNOWLEDGE: "That knowledge entry no longer exists.",
  KNOWLEDGE_REVISION: "That revision of the knowledge entry no longer exists.",
  QUICK_TASK: "That quick task no longer exists.",
  SAVED_VIEW: "That saved view no longer exists.",
  WORK_ITEM: "That work item no longer exists.",
  CHECKLIST: "That checklist item no longer exists.",
  RECORD: "That record no longer exists.",
  OBJECTIVE: "That objective no longer exists.",
  MILESTONE: "That milestone no longer exists.",
  SESSION: "That session no longer exists.",
  SETTING: "That setting doesn't exist.",
};

const lifecycleTexts: Record<string, string> = {
  ARCHIVED: "This project is archived. Restore it first.",
  TRASHED: "This project is in the Trash. Restore it first.",
};

/**
 * `INVALID_RESPONSE` 的 `details.reason`：客户端或界面自己判出来的坏应答（`packages/client` 的
 * `cursor-drain.ts`、界面 `cursor-collection.ts` 的分页校验；后者的中文 message 取 `shell.pagination`）。
 */
const pagingFailed = "The list couldn't be loaded completely. Try again.";
/** 分页子码对用户都是同一件事；子码与计数由 `ErrorState` 放进诊断区。 */
const invalidResponse: Record<string, string> = {
  DRAIN_LIMIT_REACHED: pagingFailed,
  INVALID_PAGE: pagingFailed,
  MISSING_NEXT_CURSOR: pagingFailed,
  REPEATED_CURSOR: pagingFailed,
  INVALID_DRAIN_LIMIT: pagingFailed,
};

const migration = say(
  "The database needs an update that couldn't be applied. Restore from a backup or reinstall ATM.",
);
const toolCatalog = say("ATM's tool definitions are inconsistent. Reinstall ATM.");
const sqlite = say("This copy of SQLite isn't supported. Reinstall ATM.");

/** 按码的英文提示：Rust 目录的每个码、每个界面专有码（`errors.override` 已经有的除外）。 */
const code: ErrorTexts = {
  KNOWLEDGE_UNAVAILABLE: say("The knowledge base isn't available right now. Try again shortly."),
  AGENT_DOCS_MISSING: say("Some of ATM's agent docs are missing. Repair or reinstall ATM."),
  AGENT_GUIDE_MISSING: say("The agent guide is missing. Repair or reinstall ATM."),
  AGENT_SKILLS_MISSING: say("ATM's skills are missing. Repair or reinstall ATM."),
  AGENT_SKILL_MISSING: say("A skill file is missing. Repair or reinstall ATM."),
  ATOMIC_BEGIN_REQUIRES_EXISTING_PROJECT: say("That project doesn't exist yet."),
  BACKUP_FILE_MISSING: say("The backup file is missing."),
  BACKUP_HASH_MISMATCH: say("The backup file doesn't match its checksum. It may be damaged."),
  BACKUP_INTEGRITY_FAILED: say("The file failed its integrity check. Nothing was imported."),
  BACKUP_MANIFEST_MISMATCH: (e) =>
    byReason(e) ??
    (detail(e, "reason") === "SCHEMA"
      ? "This package comes from a version with a different data structure, so it can't be imported directly."
      : "The backup doesn't match its manifest."),
  BACKUP_MANIFEST_MISSING: say("The backup has no manifest."),
  BACKUP_NOT_FOUND: say("That backup no longer exists. Refresh the list."),
  BACKUP_PROJECT_IDENTITY_MISMATCH: say("The backup belongs to a different project."),
  BACKUP_RESTORE_SCOPE_UNSUPPORTED: say(
    "Choose what to restore from this backup: a project or the knowledge base.",
  ),
  BLOCKED_REASON_REQUIRED: say("Say why the task is blocked."),
  CANDIDATE_HASH_MISMATCH: say("The content changed after it was checked. Refresh and try again."),
  CHECKLIST_NOT_FOUND: say("That checklist item no longer exists. Refresh and try again."),
  CHECKLIST_TASK_MISMATCH: say("That checklist item belongs to a different task."),
  CLAIM_OWNER_REQUIRED: say("Only the session that claimed this task can do that."),
  COMPLETION_GATE_FAILED: say(
    "This task can't be completed yet. Finish its checklist and add the required evidence first.",
  ),
  CONTINUATION_CONFLICT: say("The list changed while loading. Refresh and try again."),
  COUNTER_NOT_FOUND: say("An internal counter is missing."),
  DEPENDENCY_CYCLE: say("That dependency would create a cycle."),
  DEPENDENCY_NOT_READY: say("A work item this one depends on isn't done yet."),
  DEPENDENCY_REF_NOT_FOUND: say("A dependency points to a work item that doesn't exist."),
  DISCOVERED_FROM_REF_NOT_FOUND: say("The work item this was found from doesn't exist."),
  DUPLICATE_TOOL_DEFINITION: toolCatalog,
  EXTERNAL_NAME_MISSING: toolCatalog,
  FORBIDDEN: say("You don't have permission to do that."),
  HIERARCHY_CYCLE: say("That parent would create a cycle."),
  HIERARCHY_DEPTH: say("Work items can't be nested that deep."),
  IDEMPOTENCY_CONFLICT: say("This request was already used for a different change. Try again."),
  IMMUTABLE_RECORD: say("Records can't be edited once saved."),
  IMPORT_OBJECTIVE_MISSING: say("The import needs an objective."),
  IMPORT_SOURCE_CHANGED: say("The file changed after the preview. Preview it again."),
  INTERNAL_ERROR: say(
    "Something went wrong inside ATM. Try again, and check the log if it keeps happening.",
  ),
  INVALID_ARGUMENT: invalid,
  INVALID_CURSOR: say("The list position is no longer valid. Refresh and try again."),
  INVALID_PROJECT_CODE: say(
    "A project code must start with an uppercase letter and use 2–12 uppercase letters, digits, or hyphens.",
  ),
  INVALID_RESPONSE: (e) =>
    byReason(e) ??
    invalidResponse[detail(e, "reason") ?? ""] ??
    "ATM sent an unexpected response. Try again.",
  INVALID_TOOL_DESCRIPTION: toolCatalog,
  INVALID_TRANSITION: say(
    "The work item can't move to that status from where it is now. Refresh and try again.",
  ),
  INVALID_WORK_ITEM_KEY: say("That isn't a valid work item key."),
  METHOD_NOT_ALLOWED: say("That request isn't supported."),
  MIGRATION_FILE_MISSING: migration,
  MIGRATION_GAP: migration,
  MIGRATION_HASH_MISMATCH: migration,
  MIGRATION_HASH_ORIGIN: migration,
  MIGRATION_HISTORY_GAP: migration,
  MIGRATION_NAME_MISMATCH: migration,
  MIGRATION_PLAN_EMPTY: migration,
  MILESTONE_OBJECTIVE_MISMATCH: say("That milestone belongs to a different objective."),
  MILESTONE_NOT_FOUND: say("That milestone doesn't exist."),
  NOT_FOUND: (e) =>
    byReason(e) ??
    missingEntity[detail(e, "entity") ?? ""] ??
    "That item no longer exists. Refresh and try again.",
  OBJECTIVE_NOT_FOUND: say("That objective doesn't exist."),
  OBJECTIVE_REQUIRED: say("Choose an objective."),
  OPERATION_ID_INVALID: say("The request ID isn't valid."),
  OPERATION_NOT_FOUND: say("That operation wasn't found."),
  PARENT_REF_NOT_FOUND: say("The parent work item doesn't exist."),
  PROGRESS_NOT_FOUND: say("That progress entry doesn't exist."),
  PROJECT_ALREADY_EXISTS: say("That project already exists."),
  PROJECT_CODE_CONFLICT: (e) => {
    const reason = byReason(e);
    if (reason) return reason;
    const taken = detail(e, "code");
    const suggested = detail(e, "suggestedCode");
    if (taken && suggested) {
      return `The project code ${taken} is taken. Use another code, such as ${suggested}.`;
    }
    return "That project code is already taken.";
  },
  PROJECT_CODE_EXHAUSTED: say("No automatic project codes are left. Enter a code yourself."),
  PROJECT_DB_QUICK_CHECK_FAILED: say("A project database failed its health check."),
  PROJECT_DB_UNAVAILABLE: (e) =>
    byReason(e) ??
    lifecycleTexts[detail(e, "lifecycle") ?? ""] ??
    "The project's data isn't available right now.",
  PROJECT_LIFECYCLE_CONFLICT: (e) =>
    byReason(e) ??
    lifecycleTexts[detail(e, "lifecycle") ?? ""] ??
    "The project's state has changed. Refresh and try again.",
  PROJECT_META_MISSING: say("The project's metadata is missing."),
  PROJECT_NOT_FOUND: say("That project doesn't exist."),
  PROJECT_PATH_CONFLICT: say("Another project already uses this folder."),
  PROJECT_REQUIRED: say("Choose a project."),
  PROJECT_RESTORE_REQUEST_DECIDED: say("This restore request has already been handled."),
  PROJECT_RESTORE_REQUEST_NOT_FOUND: say("That restore request no longer exists."),
  PROJECT_UPDATE_DRAFT_NOT_FOUND: say("That project update draft no longer exists."),
  PROJECT_UPDATE_NOT_FOUND: say("That project update no longer exists."),
  RECORD_NOT_FOUND: say("That record doesn't exist."),
  RESULT_TOO_LARGE: say("The result is too large. Narrow it down and try again."),
  REVIEWER_REQUIRED: say("Only a reviewer can do that."),
  REVIEWER_SESSION_REQUIRED: say("This needs a reviewer session."),
  REVIEW_ALREADY_SUBMITTED: say("This review has already been submitted."),
  REVIEW_BINDING_MISMATCH: say("The review doesn't match the work it was requested for."),
  REVIEW_CHECKLIST_CLOSED: say("The review checklist is closed."),
  REVIEW_IDENTITY_MISMATCH: say("The reviewer must be a different agent from the author."),
  REVIEW_REQUEST_CONFLICT: say("A conflicting review request already exists."),
  REVIEW_REQUEST_NOT_FOUND: say("That review request doesn't exist."),
  REVIEW_REQUEST_REQUIRES_SESSION: say("Requesting a review needs an agent session."),
  REVIEW_TASK_CLOSED: say("The review task is closed."),
  REVIEW_TASK_INVALID: say("That isn't a valid review task."),
  SAVED_VIEW_NAME_REQUIRED: say("Give the saved view a name."),
  SESSION_CLOSED: say("That session has ended."),
  SESSION_NOT_FOUND: say("That session doesn't exist."),
  SESSION_NOT_RETIRED: say("That session is still active."),
  SESSION_REQUIRED: say("This needs an agent session."),
  SESSION_SUCCESSOR_AGENT_MISMATCH: say("The next session belongs to a different agent."),
  SESSION_SUCCESSOR_AMBIGUOUS: say("More than one session could take over. Pick one."),
  SESSION_SUCCESSOR_IDENTITY_MISMATCH: say("The next session's identity doesn't match."),
  SETTING_KEY_INVALID: (e) => {
    const reason = byReason(e);
    if (reason) return reason;
    if (detail(e, "reason") === "DEDICATED_CAPABILITY") {
      return "Change this setting with its own control.";
    }
    if (detail(e, "reason") === "NOT_WRITABLE") return "This setting can't be changed here.";
    return "Unknown setting.";
  },
  SQLITE_FTS5_TRIGRAM_REQUIRED: sqlite,
  SQLITE_VERSION_UNSAFE: sqlite,
  TASK_ALREADY_CLAIMED: say("Another session has already claimed this task."),
  UNAUTHORIZED: say("This request isn't authorized."),
  USER_AUTHORIZATION_REQUIRED: say("Only you can do this, from the ATM window."),
  VALIDATION_ERROR: invalid,
  VERSION_CONFLICT: say("This was changed somewhere else. Refresh and try again."),
  WAITING_FOR_REQUIRED: say("Say what the task is waiting for."),
  WORK_ITEM_NOT_FOUND: say("That work item doesn't exist."),
  CLAIM_NOT_OWNED: say("This task is claimed by another session."),
  PLANNING_TARGET_CLOSED: say("That objective or milestone is already closed."),
  REVIEW_SELF_NOT_ALLOWED: say("An agent can't review its own work."),
  WORK_ITEM_TERMINAL: say("This work item is already done or cancelled."),
  STORE_BUSY: say("ATM is busy. Try again in a moment."),
  SERVICE_UNAVAILABLE: say("The service isn't available right now. Try again in a moment."),
  DATABASE_DAMAGED: say("The database can't be read. Restore it from a backup first."),
  KNOWLEDGE_SLUG_CONFLICT: say("Another knowledge entry already uses this slug."),
  OPERATION_UNDONE_BY_RESTORE: say("This change was undone by a restore."),
  SCOPE_RESTORED: say(
    "This data was restored from a backup in the meantime. Refresh and try again.",
  ),
  TARGET_CHANGED: say("The target changed in the meantime. Refresh and try again."),
  EXPECTED_VERSION_REQUIRED: say("This change needs the current version. Refresh and try again."),
  PRINCIPAL_CAPABILITY_DENIED: say("This caller isn't allowed to do that."),
  RESULT_UNKNOWN: say(
    "ATM couldn't confirm whether the change was saved. Refresh to check before trying again.",
  ),
  UNFINISHED_CLAIMS: say("Some claimed tasks are still in progress."),
  NOTIFICATION_MODE_INVALID: say("That notification setting isn't valid."),
  MCP_CLIENT_UNSUPPORTED: say("That MCP client isn't supported."),
  COMMAND_EXPIRED: say("This command has expired."),
  KEY_AMBIGUOUS: say("That key could mean more than one item. Pick one of the listed keys."),
  VAULT_UNAVAILABLE: say(
    "The secret vault can't be opened with this Windows account right now. Nothing was changed.",
  ),
  VAULT_NAME_TAKEN: say("Another secret already uses this name."),
  VAULT_ITEMS_FULL: say("The secret vault is full. Delete a secret you no longer need first."),
  VAULT_ITEM_TOO_LARGE: say("This secret or its note is too large."),
  VAULT_AUDIT_UNAVAILABLE: say(
    "The secret vault couldn't record this use, so it was refused. Try again in a moment.",
  ),
  VAULT_CLIPBOARD_UNAVAILABLE: say(
    "The clipboard couldn't be set safely. Try again in a moment, or use Show instead.",
  ),
  VAULT_EXPORT_PATH_REFUSED: say(
    "Choose a file outside the project folders that doesn't exist yet.",
  ),
  SECRET_COMMAND_NOT_GRANTED: say("This command isn't approved to use secrets."),
  SECRET_COMMAND_INVALID: say("This command's program, folder or arguments aren't valid."),
  SECRET_ITEM_MISSING: say("A secret this command needs isn't available."),
  SECRET_RUN_LIMIT: say("Too many secret commands are running. Try again in a moment."),
  SECRET_RUN_NOT_FOUND: say("That secret command run wasn't found."),
  SECRET_REQUEST_LIMIT: say("This project has too many pending secret requests."),
  SECRET_VALUE_IN_TEXT: say("This text contains a stored secret. Refer to it by name instead."),
  PROJECT_PATH_UNBOUND: say("This project has no linked folder."),
  REVIEW_REEVALUATION_REQUIRED: say(
    "Two review rounds in a row asked for changes. Record a re-evaluation before requesting another review.",
  ),
  // —— 界面专有码 ——
  SERVICE_BUSY: say("ATM is busy. Try again in a moment."),
  NETWORK_ERROR: say("Couldn't reach the ATM service. Make sure ATM is running, then try again."),
  DISPATCH_STARTING: say("Dispatch is starting. Try again in a moment."),
  SYNC_STARTING: say("Phone sync is starting. Try again in a moment."),
  DISPATCH_UNAVAILABLE: (e) =>
    ({
      STARTING: "Dispatch is starting. Try again in a moment.",
      CLOSING: "ATM is quitting, so Dispatch has stopped.",
      START_FAILED: "Dispatch couldn't start (see the log). Restart ATM and try again.",
      NOT_ENABLED: "Dispatch isn't enabled in this ATM host.",
    })[e.reason ?? ""] ?? "Dispatch isn't available.",
  SYNC_UNAVAILABLE: (e) =>
    ({
      STARTING: "Phone sync is starting. Try again in a moment.",
      CLOSING: "ATM is quitting, so phone sync has stopped.",
      START_FAILED: "Phone sync couldn't start (see the log). Restart ATM and try again.",
      NOT_ENABLED: "Phone sync isn't enabled in this ATM host.",
    })[e.reason ?? ""] ?? "Phone sync isn't available.",
  DISPATCH_DISABLED: say("Claude auto-start is off. Turn it on in Settings first."),
  DISPATCH_INVALID_ARGUMENT: say("The dispatch request isn't valid."),
  DISPATCH_PROJECT_NOT_FOUND: say("That project doesn't exist."),
  DISPATCH_PROJECT_PATH_MISSING: say(
    "This project has no source folder for Claude to work in. Set the project folder first.",
  ),
  DISPATCH_TASK_NOT_FOUND: say("That task doesn't exist."),
  DISPATCH_TASK_NOT_READY: say(
    "Only Ready or Backlog tasks that nobody has claimed can be handed to Claude.",
  ),
  DISPATCH_ALREADY_ACTIVE: say("This task has already been handed to Claude."),
  DISPATCH_CLAUDE_NOT_FOUND: say("The Claude Code command line (claude) wasn't found."),
  DISPATCH_CLAUDE_NOT_LOGGED_IN: say(
    "Claude Code isn't signed in, or the sign-in expired. Run claude auth login in a terminal, then try again.",
  ),
  DISPATCH_RUN_NOT_FOUND: say("That dispatch run doesn't exist."),
  DISPATCH_RUN_NOT_ACTIVE: say("That dispatch run has already ended."),
  DISPATCH_CANCEL_FAILED: say("The Claude session couldn't be stopped. Try again."),
  DISPATCH_TOO_MANY_REQUESTS: say("Too many dispatch requests from the phone. Try again later."),
  DISPATCH_LEDGER_UNAVAILABLE: say(
    "The dispatch ledger can't be read right now, so phone dispatch is paused.",
  ),
  DISPATCH_REQUEST_STATE_LOST: say("ATM lost track of this phone request, so it won't run."),
  DISPATCH_CLOSED: say("ATM is quitting. Try again after it restarts."),
  DESK_UNAVAILABLE: say("Computer sync isn't available in this ATM host."),
  DESK_RELAY_MISSING: say("Save a relay address and token under Phone sync first."),
  DESK_NOT_ENABLED: say("Computer sync isn't on for this computer."),
  DESK_ALREADY_JOINED: say(
    "This computer is already syncing. To connect it another way, leave sync first.",
  ),
  DESK_CREDENTIALS_MISSING: say(
    "This computer is in a sync space, but its sync key is missing, so it can't sync.",
  ),
  DESK_QUOTA_FULL: say(
    "Sync storage is full. Free up space on the host's disk or on the relay, then sync again.",
  ),
  DESK_SPACE_TAKEN: say("That sync space already exists on the relay. Try again."),
  DESK_SPACE_NOT_FOUND: say(
    "The relay has no such sync space. The pairing code may be out of date.",
  ),
  DESK_NAME_TAKEN: say(
    "A computer with the same name is already in this sync space. Rename this computer, then join.",
  ),
  DESK_LEVEL_INCOMPATIBLE: say(
    "The two computers run incompatible ATM versions. Update the older one first.",
  ),
  DESK_ROSTER_BUSY: say("The computer list on the relay kept changing. Try again later."),
  DESK_ROSTER_INVALID: say("The computer list on the relay couldn't be read."),
  DESK_MANIFEST_INVALID: say("The project list on the relay couldn't be read."),
  DESK_STREAM_TAKEN: say(
    "Sync records sent earlier don't match this computer (was power lost during the last writes, or the data folder copied?). Leave sync, then connect again.",
  ),
  DESK_RANDOM_UNAVAILABLE: say("The system random number source isn't available."),
  DESK_RELAY_UNSUPPORTED: say(
    "This Mac can't connect to a relay yet. Under Multiple computers, let your other computer connect to this one.",
  ),
  DESK_RELAY_FAILED: say("The relay couldn't be reached or refused the request. Try again later."),
  DESK_FAILED: say("Sync didn't finish. Try again later."),
  DESK_HOSTING: say(
    "This computer is waiting for the other one to connect. Stop that first to connect elsewhere.",
  ),
  DESK_PORT_BUSY: say(
    "Another program is using the port for your other computer. Close it and ATM recovers by itself.",
  ),
  DESK_CODE_INVALID: say("That code isn't right. Enter the 20 characters shown on the host again."),
  DESK_CODE_REJECTED: say(
    "The host doesn't accept this code. Enter the code it's showing right now.",
  ),
  DESK_CODE_CHANGED: say(
    "The host was set up again and has a new code. Leave sync on this computer, then connect with the new code.",
  ),
  DESK_ADDRESS_INVALID: say(
    "That address isn't right. Enter the one shown on the host, such as 192.168.1.20 or mac-mini.local.",
  ),
  DESK_ADDRESS_NOT_FOUND: say(
    "No ATM host at this address. Check the address shown on the host, or use its IP address.",
  ),
  DESK_HOST_OFFLINE: say(
    "Can't reach the host. Check the address, that ATM is running there, and that both computers are on the same network.",
  ),
  DESK_VERSION_MISMATCH: say(
    "The two computers run different ATM versions. Update both to the same version first.",
  ),
  DESK_NOT_CONNECTED: say(
    "This computer isn't connected to a host on your network, so there's no address to change.",
  ),
  DESK_LAN_LINK: say(
    "A direct connection doesn't use pairing codes. Use the address and code shown on the host.",
  ),
  DESK_RELAY_LOST: say(
    "The host's sync data is gone. Leave sync on both computers, then connect them again. Tasks on both are still there.",
  ),
  DESK_RELAY_UNAVAILABLE: say("The host's sync data couldn't be opened. Restart ATM on the host."),
  // 电脑同步把密钥存储的子码直接当顶层码回（`desk_admin` 的 `fail(e.reason(), …)`），与手机同步的子码同一句
  // （评审 sync-tail R2-6）。
  SECRET_STORE_UNAVAILABLE: say(reasonTexts.SECRET_STORE_UNAVAILABLE as string),
  SECRET_STORE_UNREADABLE: say(reasonTexts.SECRET_STORE_UNREADABLE as string),
  SECRET_STORE_WRITE_FAILED: say(reasonTexts.SECRET_STORE_WRITE_FAILED as string),
  DPAPI_FAILED: say(reasonTexts.DPAPI_FAILED as string),
  PAIRING_CODE_INVALID: say(
    "That pairing code isn't valid. Paste the full code from your other computer.",
  ),
  PAIRING_CODE_EXPIRED: say("This pairing code has expired. Get a new one."),
  PAIRING_CODE_WRONG_PURPOSE: say(
    "This pairing code is for something else (for example, a phone). Get a computer pairing code.",
  ),
  ROSTER_FULL: say("This sync space already has the maximum number of computers."),
};

export const errors: Messages<typeof zh> = {
  generic: (code) => `Something went wrong (${code}).`,
  invalidField,
  override: {
    KIMI_CODE_CONFIG_INVALID_JSON:
      "~/.kimi-code/mcp.json isn't valid JSON, so ATM left it alone. Fix or move the file, then try again.",
    CLAUDE_CONFIG_INVALID_JSON:
      "Claude's config file isn't valid JSON, so ATM left it alone. Fix the file, then try again.",
    CLAUDE_CODE_CLI_NOT_FOUND:
      "The claude command line wasn't found. Claude Code integration needs it to write the config.",
    AGENT_SKILL_MODIFIED_REQUIRES_REPAIR:
      "A skill was edited by hand. Click Repair (the current files are backed up first).",
    AGENT_RULE_MODIFIED_REQUIRES_REPAIR:
      "ATM's block in the global rules was edited by hand. Click Repair (it is backed up first).",
    AGENT_RULE_NEEDS_EXPLICIT_UPDATE: "The global rules have a new version. Click Update.",
    LANGUAGE_SAVE_FAILED: "The interface language wasn't saved. Try again later.",
    LEGACY_DATA_ONLY: "This computer only has 2.x data. Convert it with ATM 3.5.0 first.",
    ATM_BRIDGE_FAILED: "The desktop app couldn't complete this request. Try again later.",
  },
  importWarning: {
    TASKS_BEFORE_FIRST_HEADING:
      "The file has tasks before its first top-level heading. They were put under an objective created for the import.",
    NO_STRUCTURE:
      "No headings or checkboxes were found. Everything will be kept as reference records.",
  },
  dispatchRun: {
    CANCELLED_BY_USER: "Cancelled by you",
    DISPATCH_TURNED_OFF: "Dispatch was turned off",
    QUEUED_BEFORE_RESTART:
      "This run was still queued when ATM restarted, so it never started. Hand the task to Claude again if needed.",
    CLAUDE_NOT_FOUND: "The Claude Code command line (claude) wasn't found",
    CLAUDE_LOGIN_REQUIRED:
      "Claude Code isn't signed in, or the sign-in expired. Run claude auth login in a terminal, then hand the task to Claude again.",
    ENDED_DURING_RESTART: "The session ended while ATM was restarting",
    LAUNCH_FAILED: "Couldn't start the session",
    TASK_CHANGED: "The task changed while it was queued",
    IDENTITY_LOST:
      "ATM couldn't confirm the Claude process, so it stopped tracking it without ending it. If it's still running, end it in Task Manager.",
    NO_RESULT: "The process ended without a result in the log",
    PROCESS_FAILED: "The process exited with an error",
  },
  code,
};
