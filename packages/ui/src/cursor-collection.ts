import { useCallback, useEffect, useRef, useState } from "react";
import { CancelledError, useQuery } from "@tanstack/react-query";
import { AyanamiClientError, type CursorPage } from "@ayanami-task/client";
import { catalogs } from "./i18n/index.js";

/**
 * 分页读取失败的 message 和服务端的一样固定写中文原文：中文界面原样显示；
 * 英文界面经 `errorText` 按 `INVALID_RESPONSE` 与 `details.reason` 渲染（ADR-018 第 3 节）。
 */
const PAGINATION = catalogs["zh-CN"].shell.pagination;

const MAX_PAGES = 100;
const MAX_ITEMS = 10_000;

export type CursorCollection<T> = {
  items: T[];
  loadedCount: number;
  hasMore: boolean;
  isLoading: boolean;
  isFetchingNextPage: boolean;
  error: unknown;
  retry: () => Promise<unknown>;
};

export type CursorCollectionEntry<T> = CursorCollection<T> & {
  key: string;
  resumeCursor: string | null;
};

export type CursorCollectionSource<T> = {
  key: string;
  loadPage: (cursor?: string) => Promise<CursorPage<T>>;
};

type InternalEntry<T> = {
  /** 这份数据属于哪个 query key。归属写在数据上，不靠「哪次请求跑过」推断。 */
  owner: string;
  items: T[];
  hasMore: boolean;
  loading: boolean;
  error: unknown;
  cursor: string | undefined;
  seenCursors: string[];
};

function errorFor(reason: string, message: string, details: Record<string, unknown> = {}) {
  return new AyanamiClientError({
    code: "INVALID_RESPONSE",
    message,
    status: 502,
    details: { reason, ...details },
  });
}

export type CursorCollectionState<T> = {
  items: T[];
  hasMore: boolean;
  cursor: string | undefined;
  seenCursors: string[];
  pageCount: number;
};

/**
 * 某个来源读取失败后点「重试」该做什么：
 * - refresh：没有剩页（刷新失败、保留着旧列表），整次刷新；
 * - resume：已经读到一些行、还有下一页，接着往下读；
 * - restart：一行都没读到（首屏就失败，或首页为空、后续页失败），从头重读这个来源。
 *   以前这里只看 hasMore，首屏失败会被当成续读，而续读要求已有行，于是按钮什么都不做。
 */
export function collectionRetryPlan(entry: {
  error: unknown;
  hasMore: boolean;
  items: readonly unknown[];
}): "none" | "refresh" | "resume" | "restart" {
  if (!entry.error) return "none";
  if (!entry.hasMore) return "refresh";
  return entry.items.length ? "resume" : "restart";
}

export type CursorPageAdvance<T> =
  | { ok: true; state: CursorCollectionState<T> }
  | { ok: false; state: CursorCollectionState<T>; error: AyanamiClientError };

/**
 * Validate and append one page. Keeping this transition pure makes the
 * retention/retry contract testable without a DOM, and both collection hooks
 * use the same fail-closed rules.
 */
export function advanceCursorPage<T>(
  current: CursorCollectionState<T>,
  page: unknown,
  options: { maxPages?: number; maxItems?: number } = {},
): CursorPageAdvance<T> {
  const maxPages = options.maxPages ?? MAX_PAGES;
  const maxItems = options.maxItems ?? MAX_ITEMS;
  const invalid = (reason: string, message: string, details: Record<string, unknown> = {}) => ({
    ok: false as const,
    state: current,
    error: errorFor(reason, message, details),
  });
  if (current.pageCount >= maxPages) {
    return invalid("DRAIN_LIMIT_REACHED", PAGINATION.drainLimit, {
      maxPages,
      maxItems,
      pageCount: current.pageCount,
      itemCount: current.items.length,
      resumeCursor: current.cursor ?? null,
    });
  }
  if (
    !page ||
    !Array.isArray((page as { items?: unknown }).items) ||
    typeof (page as { hasMore?: unknown }).hasMore !== "boolean"
  ) {
    return invalid("INVALID_PAGE", PAGINATION.invalidPage);
  }
  const typedPage = page as { items: T[]; hasMore: boolean; nextCursor?: unknown };
  const pageCount = current.pageCount + 1;
  if (current.items.length + typedPage.items.length > maxItems) {
    return invalid("DRAIN_LIMIT_REACHED", PAGINATION.drainLimit, {
      maxPages,
      maxItems,
      pageCount,
      itemCount: current.items.length,
      resumeCursor: current.cursor ?? null,
    });
  }
  if (typedPage.hasMore && (typeof typedPage.nextCursor !== "string" || !typedPage.nextCursor)) {
    return invalid("MISSING_NEXT_CURSOR", PAGINATION.missingNextCursor);
  }
  const nextCursor = typedPage.nextCursor as string | undefined;
  if (typedPage.hasMore && nextCursor !== undefined && current.seenCursors.includes(nextCursor)) {
    return invalid("REPEATED_CURSOR", PAGINATION.repeatedCursor, {
      resumeCursor: current.cursor ?? null,
    });
  }
  const nextState: CursorCollectionState<T> = typedPage.hasMore
    ? {
        items: [...current.items, ...typedPage.items],
        hasMore: true,
        cursor: nextCursor,
        seenCursors: [...current.seenCursors, nextCursor!],
        pageCount,
      }
    : {
        items: [...current.items, ...typedPage.items],
        hasMore: false,
        cursor: undefined,
        seenCursors: [...current.seenCursors],
        pageCount,
      };
  return { ok: true, state: nextState };
}

function emptyEntry<T>(owner: string): InternalEntry<T> {
  return {
    owner,
    items: [],
    hasMore: true,
    loading: false,
    error: null,
    cursor: undefined,
    seenCursors: [],
  };
}

/**
 * 一个 key 一个代数。
 *
 * 以前整个 hook 共用一个计数器：切到别的项目时，上一个项目还没读完的那一轮会被判成
 * 作废，半途收工。它既写不进界面，又占着 React Query 里那个 key 的成功结果位——
 * 缓存下来的是一份 items=[]、loading=true 的假成功，3 秒新鲜期内切回去就是一片空白。
 * 切换 key 本来就不该作废另一个 key 的读取：让它读完，缓存里留下的才是真数据。
 * 界面不会被它污染，commit 只认归属于当前 key 的那一份。
 */
export function nextGeneration(generations: Map<string, number>, key: string): number {
  const generation = (generations.get(key) ?? 0) + 1;
  generations.set(key, generation);
  return generation;
}

export function isActive(
  generations: Map<string, number>,
  key: string,
  generation: number,
): boolean {
  return (generations.get(key) ?? 0) === generation;
}

type DrainOutcome<T> =
  | { ok: true; state: CursorCollectionState<T> }
  | { ok: false; state: CursorCollectionState<T>; error: unknown }
  | { ok: "stale" };

/**
 * 把剩余分页全部读完，读完之前不碰界面。
 *
 * 以前每读完一页就提交一次：首屏表格按 100→200→300… 分几次长高，而刷新时更糟——
 * 先把已显示的列表清空成骨架屏再一页页重填。全局查询策略每 30 秒、每次窗口聚焦、
 * 每次改完任务都会刷新，列表就周期性地塌下去再长回来，滚动位置也跟着被顶走。
 */
async function drainCursorPages<T>(
  start: CursorCollectionState<T>,
  loadPage: (cursor?: string) => Promise<CursorPage<T>>,
  active: () => boolean,
): Promise<DrainOutcome<T>> {
  let state = start;
  for (;;) {
    if (!active()) return { ok: "stale" };
    if (state.pageCount >= MAX_PAGES) {
      return {
        ok: false,
        state,
        error: errorFor("DRAIN_LIMIT_REACHED", PAGINATION.drainLimit, {
          maxPages: MAX_PAGES,
          maxItems: MAX_ITEMS,
          pageCount: state.pageCount,
          itemCount: state.items.length,
          resumeCursor: state.cursor ?? null,
        }),
      };
    }
    let page: CursorPage<T>;
    try {
      page = await loadPage(state.cursor);
    } catch (error) {
      if (!active()) return { ok: "stale" };
      return { ok: false, state, error };
    }
    if (!active()) return { ok: "stale" };
    const advanced = advanceCursorPage(state, page);
    if (!advanced.ok) return { ok: false, state, error: advanced.error };
    state = advanced.state;
    if (!state.hasMore) return { ok: true, state };
  }
}

function startState<T>(entry: InternalEntry<T> | null): CursorCollectionState<T> {
  return entry
    ? {
        items: [...entry.items],
        hasMore: true,
        cursor: entry.cursor,
        seenCursors: [...entry.seenCursors],
        pageCount: entry.seenCursors.length,
      }
    : { items: [], hasMore: true, cursor: undefined, seenCursors: [], pageCount: 0 };
}

function settledEntry<T>(
  outcome: Exclude<DrainOutcome<T>, { ok: "stale" }>,
  previous: InternalEntry<T>,
  refreshing: boolean,
): InternalEntry<T> {
  if (outcome.ok === true) {
    return {
      owner: previous.owner,
      items: outcome.state.items,
      hasMore: false,
      loading: false,
      error: null,
      cursor: undefined,
      seenCursors: outcome.state.seenCursors,
    };
  }
  // 刷新失败时保留上一份完整列表，只报错；重试走整次刷新（见 retry）。
  // 首次读取或续读失败时提交已读到的部分和出错的 cursor，重试从断点续读。
  if (refreshing) return { ...previous, loading: false, error: outcome.error };
  return {
    owner: previous.owner,
    items: outcome.state.items,
    hasMore: true,
    loading: false,
    error: outcome.error,
    cursor: outcome.state.cursor,
    seenCursors: outcome.state.seenCursors,
  };
}

/**
 * 这一轮读取是不是「后台刷新」：界面保留当前显示，读完一次换上，不回到加载态。
 *
 * 以前只看「手里有没有行」。上一轮已经完整读完、结果就是 0 条的来源（没有任务的项目、
 * 空的临时任务列表）因此每次刷新都被当成首次读取，先清成加载占位——每 30 秒闪一次骨架，
 * 总览的「等你处理」也跟着退回「正在汇总」。已经完整读完的，不管几条，都算有结果。
 * 还没读过（hasMore 仍为 true）或上次失败且一行没有的，照旧显示加载态。
 */
export function keepsViewWhileRefreshing(entry: {
  items: readonly unknown[];
  loading: boolean;
  hasMore: boolean;
  error: unknown;
}): boolean {
  if (entry.items.length > 0) return true;
  return !entry.loading && !entry.hasMore && !entry.error;
}

/**
 * 一轮读取交给缓存的结果。被同一个 key 的新一轮取代时，这一轮必须彻底作废。
 *
 * 「交回上一份已结算的数据」看着稳妥，其实两头都会出事：它是这一轮开跑时拍下的快照，
 * 提交回去会把界面上更新的那一份顶掉；而首轮被取代时那份快照就是空列表，
 * 交给 React Query 就成了一次「成功读到 0 条」，3 秒新鲜期内谁来读都是空白。
 * 作废就是作废——CancelledError 让这一轮不留下任何痕迹。
 */
export function cursorFetchResult<T>(
  outcome: DrainOutcome<T>,
  previous: InternalEntry<T>,
  refreshing: boolean,
): InternalEntry<T> {
  if (outcome.ok === "stale") throw new CancelledError({ silent: true });
  return settledEntry(outcome, previous, refreshing);
}

/**
 * 挑出属于当前 key 的那一份数据：本地提交的优先，其次是 React Query 缓存里的。
 *
 * 归属以前记在一个 ref 上，只在 queryFn 真的执行时才切换。而全局策略 staleTime 是
 * 3 秒：项目 A→B→A 在这段时间内切回来会命中新鲜缓存、根本不跑 queryFn，于是归属
 * 停在 B，连 A 自己的缓存都被拒之门外——列表卡在空白加载态，直到下一次网络刷新。
 */
export function pickOwnedEntry<T>(
  key: string,
  ...candidates: (InternalEntry<T> | null | undefined)[]
): InternalEntry<T> | null {
  for (const candidate of candidates) if (candidate && candidate.owner === key) return candidate;
  return null;
}

/**
 * Read a cursor collection. The first read shows a skeleton until every page is
 * in; later refreshes keep the current rows on screen and swap in the new list
 * once, so periodic refetches never collapse the view. A failed first read keeps
 * the committed rows and the exact cursor that can be retried.
 */
export function useCursorCollection<T>(
  queryKey: readonly unknown[],
  loadPage: (cursor?: string) => Promise<CursorPage<T>>,
  enabled = true,
): CursorCollection<T> {
  const key = queryKey.map((part) => String(part)).join("\u0000");
  const loadRef = useRef(loadPage);
  loadRef.current = loadPage;
  const generationsRef = useRef(new Map<string, number>());
  const entryRef = useRef<InternalEntry<T>>(emptyEntry<T>(key));
  // 当前正在显示哪个 key。切换项目时不能拿上一个项目的列表「保留着」刷新，
  // 也不能让上一个 key 迟到的请求写进当前视图。
  const keyRef = useRef(key);
  keyRef.current = key;
  const [entry, setEntry] = useState<InternalEntry<T>>(entryRef.current);

  const commit = useCallback((next: InternalEntry<T>) => {
    if (next.owner !== keyRef.current) return;
    entryRef.current = next;
    setEntry(next);
  }, []);

  const query = useQuery<InternalEntry<T>>({
    queryKey,
    enabled,
    queryFn: async () => {
      const generation = nextGeneration(generationsRef.current, key);
      // 这一轮读谁，开跑时就定死：它可能跨过一次项目切换才读完，而 loadRef 每次渲染
      // 都会指向当前项目的读取函数——翻下一页时再去取，取到的是别人的列表。
      const load = loadRef.current;
      const current = pickOwnedEntry(key, entryRef.current) ?? emptyEntry<T>(key);
      const resume = Boolean(current.error && current.hasMore && current.items.length);
      const refreshing = !resume && keepsViewWhileRefreshing(current);
      // 加载中的占位只发给界面，不作为这一轮的返回值：切走之后这次结果仍然要写进
      // 本 key 的缓存，好让下次切回来立刻有数据，但不能写进别的 key 的视图。
      if (resume) commit({ ...current, loading: true, error: null });
      else if (!refreshing) commit({ ...emptyEntry<T>(key), loading: true });
      const outcome = await drainCursorPages(startState(resume ? current : null), load, () =>
        isActive(generationsRef.current, key, generation),
      );
      const settled = cursorFetchResult(outcome, current, refreshing);
      commit(settled);
      return settled;
    },
  });

  // 命中新鲜缓存时 queryFn 不会执行，数据只能从这里接管。
  useEffect(() => {
    const owned = pickOwnedEntry(key, query.data);
    if (!owned || owned === entryRef.current) return;
    entryRef.current = owned;
    setEntry(owned);
  }, [key, query.data]);

  const { refetch } = query;
  const retry = useCallback(async () => {
    const current = entryRef.current;
    if (!current.error) return;
    // 没有可续读的 cursor（刷新失败、保留旧列表）时重新整次刷新。
    if (!current.hasMore) return refetch();
    // 续读不推进代数：它接着当前这一轮往下读，不该把正在跑的那一轮作废。
    const generation = generationsRef.current.get(key) ?? 0;
    const load = loadRef.current;
    commit({ ...current, loading: true, error: null });
    const outcome = await drainCursorPages(startState(current), load, () =>
      isActive(generationsRef.current, key, generation),
    );
    // 续读被整轮重读顶掉了：手里这份是开跑时的旧快照，提交回去会把新的顶没。
    if (outcome.ok === "stale") return;
    commit(settledEntry(outcome, current, false));
  }, [commit, key, refetch]);

  // key 刚变、新一轮读取还没开始的那一帧，不把上一个 key 的数据当成当前数据显示；
  // 但属于这个 key 的缓存要立刻用上，不必等 queryFn 跑。
  //
  // 停用只是「这一块现在不显示」，不动手里和缓存里的数据：在途那一轮照样读完存进缓存，
  // 重新打开时立刻就有。以前是反过来做的——停用时把本地那份改写成空的占位，
  // 于是重新打开先看到的是自己写下的空白。
  const visible = !enabled
    ? { ...emptyEntry<T>(key), hasMore: false }
    : (pickOwnedEntry(key, entry, query.data) ?? { ...emptyEntry<T>(key), loading: true });
  return {
    items: visible.items,
    loadedCount: visible.items.length,
    hasMore: visible.hasMore,
    isLoading: visible.loading && visible.items.length === 0,
    isFetchingNextPage: visible.loading && visible.items.length > 0,
    error: visible.error,
    retry,
  };
}

/** The same reader for a dynamic set of project collections. */
export function useCursorCollections<T>(
  queryKey: readonly unknown[],
  sources: CursorCollectionSource<T>[],
): {
  entries: Record<string, CursorCollectionEntry<T>>;
  retry: (key: string) => Promise<unknown>;
} {
  const key = sources.map((source) => source.key).join("\u0000");
  const sourcesRef = useRef(new Map<string, CursorCollectionSource<T>>());
  sourcesRef.current = new Map(sources.map((source) => [source.key, source]));
  // 代数按项目记，不按来源集合记：谁作废谁，说的是「同一个项目的读取被新的一次接手」。
  // 按来源集合记会漏掉最要命的那一种——集合从 [X] 变成 [X, Y] 时两轮都在读 X，
  // 慢的那一轮回来会把新读到的 X 清空。
  const generationsRef = useRef(new Map<string, number>());
  const entriesRef = useRef<Record<string, InternalEntry<T>>>({});
  const [entries, setEntries] = useState<Record<string, InternalEntry<T>>>({});

  const commit = useCallback((projectKey: string, next: InternalEntry<T>) => {
    const updated = { ...entriesRef.current, [projectKey]: next };
    entriesRef.current = updated;
    setEntries(updated);
  }, []);

  /** 读一个项目；回报这一轮有没有真的结算，没结算说明它已经被新的一次读取接手了。 */
  const read = useCallback(
    async (projectKey: string, resumeOnly: boolean): Promise<boolean> => {
      const source = sourcesRef.current.get(projectKey);
      if (!source) return true;
      const current = entriesRef.current[projectKey] ?? null;
      const resume = Boolean(current?.error && current.hasMore && current.items.length);
      if (resumeOnly && !resume) return true;
      const refreshing = !resume && current !== null && keepsViewWhileRefreshing(current);
      // 续读接着当前这一次往下读，不推进代数；整轮重读才推进。
      const generation = resumeOnly
        ? (generationsRef.current.get(projectKey) ?? 0)
        : nextGeneration(generationsRef.current, projectKey);
      if (resume) commit(projectKey, { ...current!, loading: true, error: null });
      else if (!refreshing) commit(projectKey, { ...emptyEntry<T>(projectKey), loading: true });
      const outcome = await drainCursorPages(
        startState(resume ? current : null),
        (cursor) => source.loadPage(cursor),
        () => isActive(generationsRef.current, projectKey, generation),
      );
      // 这个项目已经被新一轮读取接手了：手里这份是旧快照，写回去会把新读到的清空。
      if (outcome.ok === "stale") return false;
      commit(projectKey, settledEntry(outcome, current ?? emptyEntry<T>(projectKey), refreshing));
      return true;
    },
    [commit],
  );

  const query = useQuery<Record<string, InternalEntry<T>>>({
    queryKey: [...queryKey, key],
    queryFn: async () => {
      // 已不在来源里的项目（归档、删除）从结果里去掉。
      const kept = Object.fromEntries(
        Object.entries(entriesRef.current).filter(([projectKey]) =>
          sourcesRef.current.has(projectKey),
        ),
      );
      entriesRef.current = kept;
      setEntries(kept);
      const settled = await Promise.all(sources.map((source) => read(source.key, false)));
      // 有项目被新一轮接手了：这张表里那一格还是没结算的加载占位，
      // 交出去就会被缓存成「成功读到 0 条」，回到这个来源集合时只剩一片空白。
      if (settled.includes(false)) throw new CancelledError({ silent: true });
      return entriesRef.current;
    },
  });

  useEffect(() => {
    if (!query.data || query.data === entriesRef.current) return;
    entriesRef.current = query.data;
    setEntries(query.data);
  }, [key, query.data]);

  const { refetch } = query;
  const retry = useCallback(
    async (projectKey: string) => {
      const current = entriesRef.current[projectKey];
      const plan = current ? collectionRetryPlan(current) : "none";
      if (plan === "none") return;
      if (plan === "refresh") return refetch();
      // resume 接着已读的行往下读；restart 是首屏就失败，没有可接的行，这个项目从头读一轮。
      await read(projectKey, plan === "resume");
    },
    [read, refetch],
  );

  // 按来源逐个投影，不按手里已有的格子：已不在来源里的项目（归档、删除）不再显示，
  // 不必等下一次 queryFn 清理；还没开读的来源算「正在读」。以前只投影已有的格子，
  // queryFn 开跑前那一帧一格都没有，页面就把「还没读」当成「读完了，0 条」，
  // 冷启动先闪一下「没有活动任务」。本地那份还没从缓存接手时先用缓存里的，
  // 回到读过的页面不必先看一帧加载占位。
  const projected = Object.fromEntries(
    sources
      .map(
        (source) =>
          [
            source.key,
            entries[source.key] ??
              query.data?.[source.key] ?? { ...emptyEntry<T>(source.key), loading: true },
          ] as const,
      )
      .map(([projectKey, entry]) => [
        projectKey,
        {
          key: projectKey,
          items: entry.items,
          loadedCount: entry.items.length,
          hasMore: entry.hasMore,
          isLoading: entry.loading && entry.items.length === 0,
          isFetchingNextPage: entry.loading && entry.items.length > 0,
          error: entry.error,
          resumeCursor: entry.cursor ?? null,
          retry: () => retry(projectKey),
        },
      ]),
  ) as Record<string, CursorCollectionEntry<T>>;
  return { entries: projected, retry };
}

/**
 * 列表只读到一部分（还有页在读、有剩页或读失败）时给页面的说明；读完为 null。
 * 首读还没回来时由 isLoading 管，不在这里。
 */
export function collectionIncomplete(collection: {
  error: unknown;
  hasMore: boolean;
  isFetchingNextPage: boolean;
}): { reading: boolean; error: boolean } | null {
  if (!collection.error && !collection.hasMore && !collection.isFetchingNextPage) return null;
  return { reading: collection.isFetchingNextPage, error: Boolean(collection.error) };
}
