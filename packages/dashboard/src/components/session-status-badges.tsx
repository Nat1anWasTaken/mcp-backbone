import { useDashboardConfig } from "../config"
import { useFeatures } from "../hooks/use-meta"
import type { AgentSession } from "../lib/api"
import { usesOutbox } from "../lib/tool-policy"
import { Badge } from "./ui/badge"

export function SessionStatusBadges({
  session,
}: {
  session: AgentSession<unknown>
}) {
  const config = useDashboardConfig()
  const features = useFeatures()
  const outboxed = session.tool_policy
    ? usesOutbox(session.tool_policy)
    : session.use_outbox
  return (
    <div className="gap-1 flex flex-wrap">
      {session.enabled ? (
        <Badge variant="secondary">Enabled</Badge>
      ) : (
        <Badge variant="destructive">Disabled</Badge>
      )}
      {session.read_only && <Badge variant="outline">Read-only</Badge>}
      {features.outbox && outboxed && !session.read_only && (
        <Badge variant="outline">
          Outbox{session.outbox_count > 0 && ` · ${session.outbox_count}`}
        </Badge>
      )}
      {config.sessionBadges?.(session as AgentSession<never>)}
    </div>
  )
}
