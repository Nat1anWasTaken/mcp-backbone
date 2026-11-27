import { PencilIcon } from "lucide-react"
import { Link } from "react-router"

import { RelativeTime } from "../../components/relative-time"
import { Badge } from "../../components/ui/badge"
import { Button } from "../../components/ui/button"
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "../../components/ui/card"
import { useNow } from "../../hooks/use-now"
import { useDecideToolCall } from "../../hooks/use-tool-calls"
import type { ToolCall } from "../../lib/api"
import { ToolCallArguments } from "../../components/tool-call-arguments"
import { useTools } from "../../hooks/use-tools"
import { formatCountdown } from "../../lib/format"

export function OutboxCard({ call }: { call: ToolCall }) {
  const now = useNow()
  const approve = useDecideToolCall("approve")
  const discard = useDecideToolCall("discard")
  const tools = useTools()
  const title =
    tools.data?.find((tool) => tool.name === call.tool)?.title ?? call.tool
  const deciding = approve.isPending || discard.isPending
  // Only a hint: the browser clock may be off, so the server decides whether
  // the call has expired (a late decision fails with a toast and a refetch).
  const msLeft = call.outbox_expires_at
    ? Date.parse(call.outbox_expires_at) - now
    : null

  return (
    <Card>
      <CardHeader>
        <CardTitle>{title}</CardTitle>
        <CardDescription>
          {call.session_name} · <RelativeTime value={call.created_at} />
        </CardDescription>
        {msLeft !== null && (
          <CardAction>
            <Badge variant="outline">
              {msLeft > 0
                ? `Expires in ${formatCountdown(msLeft)}`
                : "Expiring"}
            </Badge>
          </CardAction>
        )}
      </CardHeader>
      <CardContent>
        <ToolCallArguments call={call} />
      </CardContent>
      <CardFooter className="gap-2">
        <Button
          disabled={deciding}
          onClick={() => approve.mutate({ id: call.id })}
        >
          Approve
        </Button>
        <Button
          variant="outline"
          disabled={deciding}
          onClick={() => discard.mutate({ id: call.id })}
        >
          Discard
        </Button>
        <Button
          variant="ghost"
          className="ml-auto"
          render={<Link to={`/outbox/${call.id}`} />}
          nativeButton={false}
        >
          <PencilIcon />
          Review & edit
        </Button>
      </CardFooter>
    </Card>
  )
}
