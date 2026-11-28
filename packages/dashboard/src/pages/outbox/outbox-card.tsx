import { PencilIcon } from "lucide-react"
import { useState } from "react"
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
import { ApiError, type ToolCall, type ToolInfo } from "../../lib/api"
import { ToolCallArguments } from "../../components/tool-call-arguments"
import { useTools } from "../../hooks/use-tools"
import { formatCountdown } from "../../lib/format"
import {
  approveLabel,
  ToolChangeAlert,
  type ToolChange,
} from "./tool-change-alert"

export function OutboxCard({ call }: { call: ToolCall }) {
  const now = useNow()
  const approve = useDecideToolCall("approve")
  const discard = useDecideToolCall("discard")
  const tools = useTools()
  const tool = tools.data?.find((tool) => tool.name === call.tool)
  const title = tool?.title ?? call.tool
  // What the server said when approving failed, in case the tools listed
  // here are out of date.
  const [conflict, setConflict] = useState<ToolChange>(null)
  const change = conflict ?? toolChange(call, tools.data)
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
      <CardContent className="gap-4 flex flex-col">
        <ToolChangeAlert change={change} />
        <ToolCallArguments call={call} />
      </CardContent>
      <CardFooter className="gap-2">
        <Button
          variant={change === "changed" ? "destructive" : "default"}
          disabled={deciding || change === "removed"}
          onClick={() =>
            approve.mutate(
              // The warning above is in view, so this is the user's go.
              { id: call.id, acknowledge_changes: change === "changed" },
              {
                onError: (error) => setConflict(conflictOf(error)),
              }
            )
          }
        >
          {approveLabel(change, false)}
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

/** Whether the call's tool changed or is gone, judging by the tools the
 * server lists now (none until they load). */
function toolChange(call: ToolCall, tools: ToolInfo[] | undefined): ToolChange {
  if (!tools) {
    return null
  }
  const current = tools.find((tool) => tool.name === call.tool)
  if (!current) {
    return "removed"
  }
  return call.tool_hash !== null && call.tool_hash !== current.hash
    ? "changed"
    : null
}

/** What a failed approval says about the call's tool. */
function conflictOf(error: Error): ToolChange {
  if (error instanceof ApiError) {
    switch (error.code) {
      case "tool_changed":
        return "changed"
      case "tool_removed":
        return "removed"
    }
  }
  return null
}
