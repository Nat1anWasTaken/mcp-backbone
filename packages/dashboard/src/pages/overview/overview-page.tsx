import { Link } from "react-router"

import { CopyField } from "../../components/copy-field"
import { PageHeader } from "../../components/page-header"
import { Button } from "../../components/ui/button"
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "../../components/ui/card"
import { Skeleton } from "../../components/ui/skeleton"
import { LinkedAccountsCard } from "../../components/linked-accounts-card"
import { NotificationsCard } from "../../components/notifications-card"
import { useDashboardConfig } from "../../config"
import { useFeatures } from "../../hooks/use-meta"
import { useSessions } from "../../hooks/use-sessions"
import { useOutboxCount, useToolCallLog } from "../../hooks/use-tool-calls"
import { MCP_URL } from "../../lib/mcp-url"

export function OverviewPage() {
  const config = useDashboardConfig()
  const features = useFeatures()
  const sessions = useSessions()
  const calls = useToolCallLog({})
  const outbox = useOutboxCount()
  const loadedCalls = calls.data?.pages[0]?.items.length
  const sessionsLabel = config.copy.sessions.toLowerCase()

  return (
    <>
      <PageHeader title="Overview" />
      {config.overviewCards?.map((Card, i) => (
        <Card key={i} />
      ))}
      {config.links && <LinkedAccountsCard />}
      <div className="gap-4 md:grid-cols-2 grid">
        <CountCard
          title={`Active ${sessionsLabel}`}
          count={sessions.data?.length}
          to="/sessions"
          linkLabel={`View ${sessionsLabel}`}
        />
        {features.outbox ? (
          <CountCard
            title="Waiting in the outbox"
            count={outbox}
            to="/outbox"
            linkLabel="Open outbox"
          />
        ) : (
          <CountCard
            title="Recent tool calls"
            count={loadedCalls === 50 ? "50+" : loadedCalls}
            to="/activity"
            linkLabel="View activity"
          />
        )}
      </div>
      {features.push && <NotificationsCard />}
      <McpUrlCard />
    </>
  )
}

export type CountCardProps = {
  title: string
  count: number | string | undefined
  to: string
  linkLabel: string
}

export function CountCard({ title, count, to, linkLabel }: CountCardProps) {
  return (
    <Card>
      <CardHeader>
        <CardDescription>{title}</CardDescription>
        <CardTitle>
          {count === undefined ? <Skeleton className="h-6 w-8" /> : count}
        </CardTitle>
        <CardAction>
          <Button
            variant="outline"
            size="sm"
            render={<Link to={to} />}
            nativeButton={false}
          >
            {linkLabel}
          </Button>
        </CardAction>
      </CardHeader>
    </Card>
  )
}

export function McpUrlCard() {
  return (
    <Card>
      <CardHeader>
        <CardTitle>MCP server URL</CardTitle>
        <CardDescription>
          Add this URL as a custom connector in your AI client.
        </CardDescription>
        <CardAction>
          <Button
            variant="outline"
            size="sm"
            render={<Link to="/connect" />}
            nativeButton={false}
          >
            Setup guide
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <CopyField label="MCP server URL" value={MCP_URL} />
      </CardContent>
    </Card>
  )
}
