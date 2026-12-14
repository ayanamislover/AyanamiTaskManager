import {
  RelayError,
  backoffDelay,
  classifyKey,
  isSyncProtocolError,
  newCommandId,
  type CommandDoc,
  type CommandInput,
  type PairingPayload,
  type RelayChange,
  type RevokedDoc,
} from "@ayanami-task/sync-protocol";
import type { SyncBackend } from "./backend.js";
import { cacheGet, cachePut, debouncedWriter } from "./cache.js";
import {
  acksToClear,
  commandsAwaitingAck,
  commandsToSend,
  reduceCommands,
  restoreCommands,
  type CommandEvent,
  type LocalCommand,
} from "./commands.js";
import {
  applyHead,
  applyProject,
  dropProjectByHash,
  emptySnapshot,
  projectHeadByHash,
  projectsToFetch,
  snapshotScope,
  type Snapshot,
} from "./snapshot.js";

/** 配对信息：配对码的内容 + 本机设备身份。token 与 secret 只存在原生安全存储和引擎里。 */
export type Pairing = PairingPayload & { deviceId: string; deviceName: string; pairedAt: string };

export type SyncPhase =
  /** 还没开始，或 App 在后台（后台不轮询）。 */
  | "idle"
  | "connecting"
  | "live"
  /** 连不上中继，按退避重试中。 */
  | "offline"
  /** 中继拒绝了 token：重试没有意义，需要重新配对。 */
  | "denied"
  /** 配对密钥对不上或电脑已重置配对：需要重新配对。 */
  | "rekey";

export type EngineState = {
  loaded: boolean;
  phase: SyncPhase;
  snapshot: Snapshot;
  commands: LocalCommand[];
  longPoll: boolean;
  refreshing: boolean;
  /** 给用户看的最近一次错误。 */
  lastError: string | null;
  retryAt: number | null;
};

const DEVICE_HEARTBEAT_MS = 5 * 60_000;
const MAX_BACKOFF_MS = 30_000;

type Failure = { fatal: "denied" | "rekey" | null; message: string; retryAfterMs: number | null };

/** 命令队列没能写进手机本地存储：不能当成已保存，更不能当成已发出。 */
export class CommandStoreError extends Error {
  constructor() {
    super("没能把任务存到这台手机上（本地存储写不进去），所以没有发出。稍后再试一次。");
    this.name = "CommandStoreError";
  }
}

/** 引擎已经停止（配对刚被替换、解除或改名）：这次操作没有生效。 */
export class EngineStoppedError extends Error {
  constructor() {
    super("同步刚刚停止（配对被替换或解除），这条任务没有保存，请重新发一次。");
    this.name = "EngineStoppedError";
  }
}

export function describeFailure(error: unknown): Failure {
  if (error instanceof CommandStoreError) {
    return { fatal: null, message: error.message, retryAfterMs: null };
  }
  if (error instanceof RelayError) {
    if (error.isAuthFailure) {
      return {
        fatal: "denied",
        message:
          "中继不再接受这台手机的 token，可能已在电脑上被吊销。请在电脑 ATM「设置 → 手机同步」重新获取配对码。",
        retryAfterMs: null,
      };
    }
    if (error.status === 0) {
      return { fatal: null, message: "连不上中继，检查一下网络", retryAfterMs: null };
    }
    if (error.status === 429) {
      return {
        fatal: null,
        message: "请求太频繁，中继让稍后再试",
        retryAfterMs: error.retryAfter ? error.retryAfter * 1000 : null,
      };
    }
    return { fatal: null, message: `中继出错：${error.message}`, retryAfterMs: null };
  }
  if (isSyncProtocolError(error)) {
    if (error.code === "KEY_MISMATCH" || error.code === "DECRYPT_FAILED") {
      return { fatal: "rekey", message: error.message, retryAfterMs: null };
    }
    return { fatal: null, message: error.message, retryAfterMs: null };
  }
  const message = error instanceof Error ? error.message : String(error);
  return { fatal: null, message: `同步出错：${message}`, retryAfterMs: null };
}

function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal.aborted) return resolve();
    const timer = setTimeout(done, ms);
    function done() {
      clearTimeout(timer);
      signal.removeEventListener("abort", done);
      resolve();
    }
    signal.addEventListener("abort", done, { once: true });
  });
}

export type EngineOptions = {
  backend: SyncBackend;
  pairing: Pairing;
  appVersion: string;
  now?: () => number;
};

/**
 * 手机侧同步引擎：缓存 → 连接 → 全量读一次 → 跟变更流（长轮询或 3 s 轮询）。
 * App 进后台时 pause()，回前台 start()；下拉刷新 refresh() 打断当前等待立刻全量重读。
 */
export class SyncEngine {
  readonly #backend: SyncBackend;
  readonly #pairing: Pairing;
  readonly #appVersion: string;
  readonly #now: () => number;
  readonly #listeners = new Set<() => void>();
  readonly #snapshotWriter = debouncedWriter("snapshot", 400);
  #state: EngineState;
  #running = false;
  #connected = false;
  #forceFull = true;
  #failures = 0;
  #controller: AbortController | null = null;
  #lastDeviceWrite = 0;
  #loop: Promise<void> | null = null;
  /** 每次 start/pause/stop 加一；循环只在自己那一代里跑，旧循环看到代数变了就退出。 */
  #generation = 0;
  /** stop() 之后为真：实例作废，不再写缓存、不再联网，也不会被晚到的操作重新拉起。 */
  #disposed = false;
  #commandWrites: Promise<unknown> = Promise.resolve();

  constructor(options: EngineOptions) {
    this.#backend = options.backend;
    this.#pairing = options.pairing;
    this.#appVersion = options.appVersion;
    this.#now = options.now ?? Date.now;
    this.#state = {
      loaded: false,
      phase: "idle",
      snapshot: emptySnapshot(options.backend.spaceId, snapshotScope(options.pairing)),
      commands: [],
      longPoll: false,
      refreshing: false,
      lastError: null,
      retryAt: null,
    };
  }

  get pairing(): Pairing {
    return this.#pairing;
  }

  getState = (): EngineState => this.#state;

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  #set(patch: Partial<EngineState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }

  #setSnapshot(snapshot: Snapshot): void {
    if (snapshot === this.#state.snapshot) return;
    this.#set({ snapshot });
    this.#snapshotWriter.write(snapshot);
  }

  /**
   * 命令队列的变化：先落盘，写成功才公布。写入串行，免得两次变化基于同一个旧队列互相覆盖。
   * 落盘失败抛 CommandStoreError——入队要如实告诉用户；回执没存下就不能去删中继上的那份。
   */
  #dispatch(event: CommandEvent): Promise<void> {
    const next = this.#commandWrites.then(async () => {
      // 排在 stop 之后才轮到的写入作废：调用方可能正要清缓存，或换一台引擎读它。
      if (this.#disposed) throw new EngineStoppedError();
      const commands = reduceCommands(this.#state.commands, event);
      if (commands === this.#state.commands) return;
      if (!(await cachePut("commands", commands))) throw new CommandStoreError();
      this.#set({ commands });
    });
    this.#commandWrites = next.catch(() => undefined);
    return next;
  }

  /**
   * 读本地缓存。快照（含变更游标）只在「中继 + 应用 + 空间」完全一致时采用：
   * 换了任何一项，旧游标拿到新中继上会被拒（400），旧快照也不是这份数据。
   */
  async load(): Promise<void> {
    const [snapshot, commands] = await Promise.all([
      cacheGet<Snapshot>("snapshot"),
      cacheGet<unknown>("commands"),
    ]);
    const usable = snapshot && snapshot.scope === this.#state.snapshot.scope ? snapshot : null;
    let restored = restoreCommands(commands).filter(
      (command) => command.doc.device.id === this.#pairing.deviceId,
    );
    const expired = reduceCommands(restored, { type: "expire", now: this.#now() });
    // 作废要落盘：结局时间定在这一次，之后的加载按它算保留期，不会每次重算（评审 R10-P1-01）。存不进去下次再算。
    const changed = expired !== restored;
    restored = reduceCommands(expired, { type: "prune", now: this.#now() });
    if (changed) await cachePut("commands", restored);
    this.#set({ loaded: true, snapshot: usable ?? this.#state.snapshot, commands: restored });
  }

  start(): void {
    if (this.#running || this.#disposed) return;
    if (this.#state.phase === "denied" || this.#state.phase === "rekey") return;
    this.#running = true;
    this.#forceFull = true;
    const generation = ++this.#generation;
    this.#set({ phase: this.#state.snapshot.syncedAt ? this.#state.phase : "connecting" });
    // pause 之后旧循环可能还卡在一次请求里没退出：等它退完再开新一轮，同一时刻只有一个循环读写。
    const previous = this.#loop;
    const loop: Promise<void> = (async () => {
      if (previous) await previous.catch(() => undefined);
      await this.#run(generation);
    })().finally(() => {
      if (this.#loop === loop) this.#loop = null;
    });
    this.#loop = loop;
  }

  /** 进后台：停止轮询，尽量告诉电脑这台手机下线了。 */
  pause(): void {
    if (!this.#running) return;
    this.#running = false;
    this.#generation += 1;
    this.#controller?.abort();
    this.#set({ phase: "idle", refreshing: false });
    void this.#snapshotWriter.flush();
    if (this.#connected) void this.#writeOwnDevice("offline").catch(() => undefined);
    // 回前台时重新报一次在线（刚才写的是 offline）。
    this.#lastDeviceWrite = 0;
  }

  refresh(): void {
    if (this.#disposed) return;
    if (this.#state.phase === "denied" || this.#state.phase === "rekey") return;
    this.#forceFull = true;
    this.#set({ refreshing: true });
    if (!this.#running) this.start();
    else this.#controller?.abort();
  }

  /**
   * 终止这个实例（换配对、解除配对、改名时用；进后台用 pause）。返回前等正在写的命令队列落完盘，
   * 调用方随后清缓存或让新引擎读缓存才不会和它交错；还没轮到的写入直接作废。
   */
  async stop(): Promise<void> {
    this.#disposed = true;
    this.#running = false;
    this.#generation += 1;
    this.#controller?.abort();
    await this.#loop;
    await this.#commandWrites;
    await this.#snapshotWriter.flush();
  }

  /**
   * 发命令：先落盘（失败抛 CommandStoreError；引擎已停止抛 EngineStoppedError，都什么都不发），
   * 再让循环去发。返回本地命令 ID。
   */
  async submit(input: CommandInput): Promise<string> {
    const doc = {
      v: 1,
      id: newCommandId(this.#pairing.deviceId, this.#now()),
      device: { id: this.#pairing.deviceId, name: this.#pairing.deviceName },
      at: new Date(this.#now()).toISOString(),
      ...input,
    } as CommandDoc;
    await this.#dispatch({ type: "enqueue", doc });
    // 落盘期间引擎被停掉：命令已经存下，同一配对的下一台引擎会从缓存里接着发；这里不能把旧实例拉起来。
    if (this.#disposed) return doc.id;
    this.#backend.poke();
    if (this.#running) this.#controller?.abort();
    else this.start();
    return doc.id;
  }

  /** 从列表移除；本地存储写不进去时返回 false，列表保持原样。 */
  async dismiss(id: string): Promise<boolean> {
    try {
      await this.#dispatch({ type: "dismiss", id });
      await this.#dispatch({ type: "prune", now: this.#now() });
      return true;
    } catch {
      return false;
    }
  }

  async #run(generation: number): Promise<void> {
    const alive = () => this.#running && generation === this.#generation;
    while (alive()) {
      const controller = new AbortController();
      this.#controller = controller;
      try {
        if (!this.#connected) {
          const { longPoll } = await this.#backend.connect(this.#state.snapshot.cursor);
          this.#connected = true;
          this.#forceFull = true;
          this.#set({ longPoll });
          await this.#writeOwnDevice("online").catch(() => undefined);
        }
        if (this.#forceFull) {
          this.#forceFull = false;
          await this.#fullSync();
          // 读到撤销标记：已经停下并标成 rekey，不能再往下走（#markLive 会把它盖回 live）。
          if (!alive()) break;
        }
        await this.#flushOutbox();
        this.#markLive();
        if (this.#now() - this.#lastDeviceWrite > DEVICE_HEARTBEAT_MS) {
          await this.#writeOwnDevice("online").catch(() => undefined);
        }
        if (controller.signal.aborted) continue;
        const batch = await this.#backend.nextChanges(controller.signal);
        if (batch.reset) {
          this.#forceFull = true;
        } else {
          await this.#applyChanges(batch.changes);
          if (!alive()) break;
        }
        this.#setSnapshot({ ...this.#state.snapshot, cursor: batch.cursor });
        this.#markLive();
      } catch (error) {
        if (!alive()) break;
        // 刷新或新命令打断了等待：不算失败，直接进入下一轮。
        if (controller.signal.aborted) continue;
        const failure = describeFailure(error);
        if (failure.fatal) {
          this.#running = false;
          this.#set({
            phase: failure.fatal,
            lastError: failure.message,
            refreshing: false,
            retryAt: null,
          });
          break;
        }
        this.#failures += 1;
        this.#connected = false;
        const delay = Math.min(
          MAX_BACKOFF_MS,
          failure.retryAfterMs ?? backoffDelay(this.#failures),
        );
        this.#set({
          phase: "offline",
          lastError: failure.message,
          refreshing: false,
          retryAt: this.#now() + delay,
        });
        await sleep(delay, controller.signal);
      }
    }
    if (generation === this.#generation) this.#controller = null;
  }

  #markLive(): void {
    this.#failures = 0;
    const patch: Partial<EngineState> = {};
    if (this.#state.phase !== "live") patch.phase = "live";
    if (this.#state.lastError) patch.lastError = null;
    if (this.#state.retryAt) patch.retryAt = null;
    if (this.#state.refreshing) patch.refreshing = false;
    if (Object.keys(patch).length > 0) this.#set(patch);
    this.#setSnapshot({ ...this.#state.snapshot, syncedAt: new Date(this.#now()).toISOString() });
  }

  async #writeOwnDevice(state: "online" | "offline"): Promise<void> {
    this.#lastDeviceWrite = this.#now();
    await this.#backend.writeDevice({
      v: 1,
      id: this.#pairing.deviceId,
      name: this.#pairing.deviceName,
      kind: "android",
      role: "client",
      app: `atm-mobile/${this.#appVersion}`.slice(0, 32),
      at: new Date(this.#now()).toISOString(),
      state,
    });
  }

  /**
   * 这个空间已经作废（电脑重置了配对）：停下循环，等用户重新扫码。
   * 不再写心跳，也不再发命令——发进旧空间的命令没有人会读。
   */
  #revoke(revoked: RevokedDoc | null): void {
    this.#running = false;
    const host = revoked?.host.name.trim();
    this.#set({
      phase: "rekey",
      lastError: `${host ? `电脑「${host}」` : "电脑端"}已经重置了配对，这台手机需要重新扫码`,
      refreshing: false,
      retryAt: null,
    });
  }

  async #fullSync(): Promise<void> {
    // 先看撤销标记，与头部在不在无关：清理旧空间可能只成功了一部分（头部还留着），
    // 离线回来的手机从空游标起步又跳过了历史变更，只能靠这一步发现配对已作废。
    const revoked = await this.#backend.readRevoked();
    if (revoked) return this.#revoke(revoked);
    const head = await this.#backend.readHead();
    if (!head) {
      // 没有头部也没有撤销标记：电脑还没发布过。
      this.#setSnapshot({ ...this.#state.snapshot, head: null, projects: {}, host: null });
    } else {
      this.#setSnapshot(applyHead(this.#state.snapshot, head));
      await this.#fetchProjects(projectsToFetch(this.#state.snapshot).map((project) => project.h));
      const host = await this.#backend.readDevice(head.host.id);
      this.#setSnapshot({ ...this.#state.snapshot, host });
    }
    await this.#checkAcks(commandsAwaitingAck(this.#state.commands).map((c) => c.doc.id));
    await this.#clearAcks();
  }

  async #fetchProjects(hashes: Iterable<string>): Promise<void> {
    for (const hash of new Set(hashes)) {
      const head = projectHeadByHash(this.#state.snapshot, hash);
      if (!head) continue;
      const doc = await this.#backend.readProject(hash);
      this.#setSnapshot(
        doc
          ? applyProject(this.#state.snapshot, head, doc)
          : dropProjectByHash(this.#state.snapshot, hash),
      );
    }
  }

  async #flushOutbox(): Promise<void> {
    for (const command of commandsToSend(this.#state.commands)) {
      try {
        await this.#backend.writeCommand(command.doc);
        await this.#dispatch({
          type: "send-ok",
          id: command.doc.id,
          at: new Date(this.#now()).toISOString(),
        });
      } catch (error) {
        await this.#dispatch({
          type: "send-error",
          id: command.doc.id,
          message: describeFailure(error).message,
        }).catch(() => undefined);
        throw error;
      }
    }
    await this.#dispatch({ type: "expire", now: this.#now() });
  }

  async #checkAcks(ids: readonly string[]): Promise<void> {
    for (const id of ids) {
      const ack = await this.#backend.readAck(id);
      if (!ack) continue;
      await this.#dispatch({ type: "ack", ack });
    }
  }

  async #clearAcks(): Promise<void> {
    for (const command of acksToClear(this.#state.commands)) {
      await this.#backend.deleteAck(command.doc.id);
      await this.#dispatch({ type: "ack-cleared", id: command.doc.id });
    }
    await this.#dispatch({ type: "prune", now: this.#now() });
  }

  async #applyChanges(changes: readonly RelayChange[]): Promise<void> {
    const spaceId = this.#backend.spaceId;
    const awaiting = new Set(commandsAwaitingAck(this.#state.commands).map((c) => c.doc.id));
    let headChanged = false;
    let revokedChanged = false;
    let hostChanged = false;
    const projectHashes = new Set<string>();
    const acks = new Set<string>();
    for (const change of changes) {
      const key = classifyKey(spaceId, change.key);
      // 分片的第 0 片最后写（提交点），所以只看第 0 片的变更就够了。
      if (!key || key.part > 0) continue;
      switch (key.kind) {
        case "head":
          headChanged = true;
          break;
        case "revoked":
          if (change.op === "put") revokedChanged = true;
          break;
        case "project":
          if (change.op === "delete")
            this.#setSnapshot(dropProjectByHash(this.#state.snapshot, key.hash));
          else projectHashes.add(key.hash);
          break;
        case "ack":
          if (change.op === "put" && awaiting.has(key.id)) acks.add(key.id);
          break;
        case "device":
          if (key.id === this.#state.snapshot.head?.host.id) hostChanged = true;
          break;
        case "command":
          break;
      }
    }
    if (revokedChanged) {
      // 以能解开的标记为准：解不开会抛 DECRYPT_FAILED，同样按 rekey 处理。
      const revoked = await this.#backend.readRevoked();
      if (revoked) return this.#revoke(revoked);
    }
    if (headChanged) {
      const head = await this.#backend.readHead();
      if (!head) {
        // 头部被删只会发生在重置配对清空旧空间时；撤销标记随后才写，这里先按作废处理。
        return this.#revoke(await this.#backend.readRevoked().catch(() => null));
      }
      this.#setSnapshot(applyHead(this.#state.snapshot, head));
      for (const project of projectsToFetch(this.#state.snapshot)) projectHashes.add(project.h);
    }
    await this.#fetchProjects(projectHashes);
    if (hostChanged && this.#state.snapshot.head) {
      const host = await this.#backend.readDevice(this.#state.snapshot.head.host.id);
      this.#setSnapshot({ ...this.#state.snapshot, host });
    }
    if (acks.size > 0) {
      await this.#checkAcks([...acks]);
      await this.#clearAcks();
    }
  }
}
