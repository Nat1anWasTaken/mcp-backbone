import { ArrowLeftIcon } from "lucide-react"
import { Link } from "react-router"

import { ErrorAlert } from "../../components/error-alert"
import { PageHeader } from "../../components/page-header"
import { Button } from "../../components/ui/button"
import { Skeleton } from "../../components/ui/skeleton"
import { useDashboardConfig } from "../../config"
import { useRequiredParam } from "../../hooks/use-required-param"
import { useSession } from "../../hooks/use-sessions"
import type { AgentSession } from "../../lib/api"
import { formatDateTime } from "../../lib/format"
import { DisconnectSessionButton } from "./disconnect-session-button"
import { SessionNameForm } from "./session-name-form"
import { SessionPermissionsCard } from "./session-permissions-card"
import { SessionRecentActivityCard } from "./session-recent-activity-card"
import { SessionToolsCard } from "./session-tools-card"

export function SessionDetailPage() {
  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        className="self-start"
        render={<Link to="/sessions" />}
        nativeButton={false}
      >
        <ArrowLeftIcon />
        {useDashboardConfig().copy.sessions}
      </Button>
      <SessionDetailContent />
    </>
  )
}

function SessionDetailContent() {
  const session = useSession(useRequiredParam("id"))

  if (session.isPending) {
    return <Skeleton className="h-96 w-full" />
  }
  if (session.isError) {
    return (
      <ErrorAlert title="Couldn't load this session" error={session.error} />
    )
  }
  return <SessionDetail session={session.data} />
}

function SessionDetail({ session }: { session: AgentSession<unknown> }) {
  const config = useDashboardConfig()
  const ToolsCard = config.sessionToolsCard ?? SessionToolsCard
  const details = [
    session.client_name ?? session.client_id,
    session.origin,
    `connected ${formatDateTime(session.created_at)}`,
  ]

  return (
    <>
      <PageHeader
        title={session.name}
        description={details.filter(Boolean).join(" · ")}
        actions={<DisconnectSessionButton session={session} />}
      />
      <SessionNameForm session={session} />
      <SessionPermissionsCard session={session} />
      {ToolsCard && <ToolsCard session={session as AgentSession<never>} />}
      {config.sessionCards?.map((Card, i) => (
        <Card key={i} session={session as AgentSession<never>} />
      ))}
      <SessionRecentActivityCard sessionId={session.id} />
    </>
  )
}
