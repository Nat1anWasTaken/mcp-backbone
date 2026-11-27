import { useQuery } from "@tanstack/react-query"

import { api, type Meta } from "../lib/api"

/** What the server says about itself; it does not change while it runs. */
export function useMeta() {
  return useQuery({
    queryKey: ["meta"],
    queryFn: () => api.get<Meta>("/api/meta"),
    staleTime: Infinity,
  })
}

/** The server's optional features, all off until `/api/meta` loads. */
export function useFeatures(): Meta["features"] {
  return useMeta().data?.features ?? { outbox: false, push: false }
}
