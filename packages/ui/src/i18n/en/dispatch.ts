import type { Messages } from "../types.js";
import type { dispatch as zh } from "../zh-CN/dispatch.js";

export const dispatch: Messages<typeof zh> = {
  title: "Claude auto-start",
  hostWithoutDispatch:
    "This ATM host doesn't have Claude dispatch (standalone daemon or older version).",
  loadFailed: "Couldn't read the dispatch status, so it can't be shown or changed.",
  intro:
    'Works only on tasks you explicitly hand to Claude; it never picks tasks on its own. After you tick "Hand to Claude" on the phone or click "Hand to Claude" in the task details, ATM starts a Claude Code session in the project folder that claims the task, refines the goal and gets to work.',
  autoStart: "Auto-start",
  autoStartHint: 'Off by default. While off, "Hand to Claude" from the phone is refused',
  toggle: { pending: "Switching", on: "On", off: "Off" },
  turnedOn: "Claude auto-start turned on",
  turnedOff: "Claude auto-start turned off",
  saved: "Auto-start settings saved",
  save: "Save settings",
  claude: {
    name: "Claude Code",
    notFound: "Not found",
    notFoundDetail:
      "The claude command line wasn't found. Install Claude Code and restart ATM to dispatch",
    notLoggedIn: "Not signed in",
    found: (version) => (version ? `Found · ${version}` : "Found"),
    loggedIn: (path, method) => `${path} · signed in (${method})`,
  },
  login: {
    line: {
      before: "Claude Code isn't signed in or the sign-in expired. Run ",
      after: " in a terminal on this computer so dispatches can start",
    },
    token: {
      before: "To stay signed in for good, run ",
      middle: " to create a one-year token, set it as the user environment variable ",
      after: " and restart ATM",
    },
    copy: "Copy command",
    copied: "Command copied. Paste it into a terminal and run it",
  },
  fields: {
    permissionMode: "Permission mode",
    concurrency: "Run at once",
    concurrencyAria: "Maximum sessions running at once",
    model: "Model",
    modelPlaceholder: "Claude Code default",
    effort: "Effort",
  },
  permission: {
    auto: {
      label: "Auto (recommended)",
      description: "Claude Code decides what it can do directly and stops when unsure.",
    },
    acceptEdits: {
      label: "Accept edits",
      description:
        "File edits no longer ask; commands still follow Claude Code's permission rules.",
    },
    bypassPermissions: {
      label: "Skip all confirmations",
      description:
        "Risky: the session can run any command and change any file without asking. Use only in repositories you trust.",
    },
    plan: {
      label: "Plan only",
      description: "Reads code and refines the task goal and plan without changing files.",
    },
  },
  modeNote: (label, description) => `${label}: ${description}`,
  effortDefault: "Default",
  concurrency: (count, recommended) => (recommended ? `${count} (recommended)` : String(count)),
  modelProblem: "The model name can only use letters, digits and . _ -",
  confirmBypass: {
    title: "Skip all confirmations",
    message:
      "Dispatched Claude sessions will be able to run any command and change any file without asking. Only use this in repositories you trust.",
    confirm: "Use anyway",
  },
  state: {
    queued: "Queued",
    running: "Running",
    succeeded: "Done",
    failed: "Failed",
    cancelled: "Cancelled",
  },
  origin: { mobile: "phone", desktop: "desktop" },
  runs: {
    title: "Recent dispatches",
    from: (origin, window) => `From ${origin} · ${window}`,
    started: (time) => `Started ${time}`,
    submitted: (time) => `Submitted ${time}`,
    ended: (start, time) => `${start} · ended ${time}`,
    session: { before: "Session ", after: " · resume with claude -r" },
    copySession: "Copy session ID",
    copySessionAria: (key) => `Copy the session ID of ${key}`,
    sessionCopied: (command) =>
      `Session ID copied. Run ${command} in the project folder to continue the conversation`,
    cancel: "Stop",
    cancelled: "Dispatch stopped",
    cancelFailed: "Couldn't stop the dispatch: ",
    confirmCancel: {
      title: "Stop this dispatch",
      message: (key) =>
        `Stops the Claude session for ${key}. Progress already written to ATM is kept, and you can still resume the session with claude -r.`,
      confirm: "Stop session",
    },
    empty:
      'No dispatches yet. Click "Hand to Claude" in the task details, or tick "Hand to Claude" when creating a task on the phone.',
  },
  ledger: {
    unavailable:
      'The phone dispatch log on this computer can\'t be read right now (file permission or disk problem). To avoid running the same command twice, "Hand to Claude" from the phone is refused until it can be read again. Dispatching on this computer is not affected.',
    lost: (before, until) =>
      `The phone dispatch log on this computer was damaged: phone dispatches sent at or before ${before} that this computer has no record of can't be confirmed as run, so they were all refused. If needed, "Hand to Claude" again on the phone${
        until ? `. This notice disappears at ${until}` : ""
      }.`,
  },
  task: {
    badge: (state) => `Claude ${state.toLowerCase()}`,
    handOff: "Hand to Claude",
    handingOff: "Handing to Claude",
    handedOff: (key) => `${key} handed to Claude`,
    failed: "Couldn't hand to Claude: ",
  },
};
