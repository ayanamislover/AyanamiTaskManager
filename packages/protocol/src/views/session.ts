/** Canonical application/REST view. MCP owns the snake_case projection. */
export type SessionView = {
  id: string;
  agentId: string;
  displayName: string;
  clientKind: string;
  capabilities: unknown[];
  parentSessionId: string | null;
  predecessorSessionId: string | null;
  threadId: string | null;
  role: "PRIMARY" | "SUBAGENT" | "REVIEWER" | "OBSERVER";
  cwd: string | null;
  workState: string;
  connectionState: string;
  currentTaskKey: string | null;
  heartbeatAt: string | null;
  lastSeenAt: string;
  version: number;
  startedAt: string;
  updatedAt: string;
  closedAt: string | null;
  retirementReason: string | null;
  closeReason: string | null;
  git: {
    available: boolean;
    repoRoot: string | null;
    worktreeRoot: string | null;
    commonDir: string | null;
    isLinkedWorktree: boolean | null;
    branch: string | null;
    head: string | null;
    detached: boolean | null;
    dirty: boolean | null;
    error: string | null;
  };
};

export type SessionPage = {
  items: SessionView[];
  nextCursor: string | null;
  hasMore: boolean;
};
