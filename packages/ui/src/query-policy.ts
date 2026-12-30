import { QueryClient } from "@tanstack/react-query";

export const ATM_QUERY_REFRESH_INTERVAL_MS = 30_000;

export function createAyanamiQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        // 404 是「宿主没有这一项」，再问一次还是没有。
        retry: (failures, error) => failures < 1 && (error as { status?: unknown }).status !== 404,
        staleTime: 3000,
        refetchInterval: ATM_QUERY_REFRESH_INTERVAL_MS,
        refetchOnWindowFocus: true,
      },
      mutations: { retry: false },
    },
  });
}
