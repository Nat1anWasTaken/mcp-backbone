import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { toast } from "sonner"

import { api, type AgentSession } from "../lib/api"

export type SessionPatch<S = unknown> = Partial<
  Pick<
    AgentSession<S>,
    | "name"
    | "enabled"
    | "read_only"
    | "allowed_tools"
    | "scope"
    | "use_outbox"
    | "outbox_ttl_minutes"
  >
>

export const sessionsQueryKey = ["sessions"] as const
const sessionQueryKey = (id: string) => [...sessionsQueryKey, id] as const

export function useSessions<S = unknown>() {
  return useQuery({
    queryKey: sessionsQueryKey,
    queryFn: () => api.get<AgentSession<S>[]>("/api/sessions"),
  })
}

export function useSession<S = unknown>(id: string) {
  return useQuery({
    queryKey: sessionQueryKey(id),
    queryFn: () => api.get<AgentSession<S>>(`/api/sessions/${id}`),
  })
}

/**
 * Applies a patch optimistically. Patches may overlap (several controls), so
 * instead of rolling back to a possibly stale snapshot, the session is
 * refetched once the last in-flight patch settles.
 */
export function useUpdateSession<S = unknown>(id: string) {
  const queryClient = useQueryClient()
  const queryKey = sessionQueryKey(id)
  const mutationKey = ["update-session", id]
  return useMutation({
    mutationKey,
    mutationFn: (patch: SessionPatch<S>) =>
      api.patch<AgentSession<S>>(`/api/sessions/${id}`, patch),
    onMutate: async (patch) => {
      await queryClient.cancelQueries({ queryKey })
      queryClient.setQueryData<AgentSession<S>>(
        queryKey,
        (session) => session && { ...session, ...patch }
      )
    },
    onSuccess: () => toast.success("Saved"),
    onError: (error) =>
      toast.error("Couldn't save changes", { description: error.message }),
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey }) === 1) {
        return queryClient.invalidateQueries({ queryKey: sessionsQueryKey })
      }
    },
  })
}

export function useDeleteSession(id: string) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: () => api.delete(`/api/sessions/${id}`),
    onSuccess: () => {
      queryClient.removeQueries({ queryKey: sessionQueryKey(id) })
      return queryClient.invalidateQueries({ queryKey: sessionsQueryKey })
    },
  })
}
