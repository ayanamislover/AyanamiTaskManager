import { QueryClient } from "@tanstack/react-query";

export const ATM_QUERY_REFRESH_INTERVAL_MS = 30_000;

export function createAyanamiQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      // 服务就在本机：电脑断了网也照常读写。默认的 "online" 会让请求一直等到网络回来，界面停在旧的样子。
      queries: {
        networkMode: "always",
        // 404 是「宿主没有这一项」，再问一次还是没有。
        retry: (failures, error) => failures < 1 && (error as { status?: unknown }).status !== 404,
        staleTime: 3000,
        refetchInterval: ATM_QUERY_REFRESH_INTERVAL_MS,
        refetchOnWindowFocus: true,
      },
      mutations: { networkMode: "always", retry: false },
    },
  });
}
