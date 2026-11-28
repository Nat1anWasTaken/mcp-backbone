import { useQuery } from "@tanstack/react-query"

import { api, type ToolInfo } from "../lib/api"

export const toolsQueryKey = ["tools"] as const

/** The service's tools. They can change while the server runs (e.g. when
 * the service bridges another MCP server), so they go stale after a few
 * minutes and are refetched whenever the dashboard regains focus. `X` is
 * the shape of the tools' `extra`. */
export function useTools<X = never>() {
  return useQuery({
    queryKey: toolsQueryKey,
    queryFn: () => api.get<ToolInfo<X>[]>("/api/tools"),
    staleTime: 5 * 60_000,
    refetchOnWindowFocus: "always",
  })
}
