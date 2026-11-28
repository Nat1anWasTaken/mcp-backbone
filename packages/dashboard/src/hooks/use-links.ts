import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"

import { useDashboardConfig, type LinkHealth } from "../config"
import { api, type KeyedLink } from "../lib/api"
import { linkHealth } from "../lib/link-health"
import { meQueryKey, useSignedInMe } from "./use-me"

export const linksQueryKey = ["links"] as const

/** Every link of the user's, by key. */
export function useLinks({ enabled = true }: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: linksQueryKey,
    queryFn: () => api.get<KeyedLink[]>("/api/links"),
    enabled,
  })
}

/** Disconnects the link with the given key. */
export function useDeleteLink() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (key: string) =>
      api.delete(`/api/links/${encodeURIComponent(key)}`),
    // `/api/me` reports the link too.
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: linksQueryKey }),
        queryClient.invalidateQueries({ queryKey: meQueryKey }),
      ]),
  })
}

/** What the banners and the consent screen say about the user's links:
 * `links.health` of the config when set (nothing until the links load),
 * otherwise `linkHealth`. For components inside `<RequireAuth>`. */
export function useLinkHealth(): LinkHealth[] {
  const config = useDashboardConfig()
  const me = useSignedInMe()
  const health = config.links?.health
  const links = useLinks({ enabled: health !== undefined })
  if (!health) {
    return [linkHealth(config, me)]
  }
  return links.data ? health(links.data, me) : []
}
