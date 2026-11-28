import { ArrowLeftIcon, RotateCcwIcon } from "lucide-react"
import { useState, type ReactNode } from "react"
import { Link } from "react-router"

import { ErrorAlert } from "../../components/error-alert"
import { PageHeader } from "../../components/page-header"
import { RelativeTime } from "../../components/relative-time"
import { ToolCallStatusBadge } from "../../components/tool-call-status-badge"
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
import { Skeleton } from "../../components/ui/skeleton"
import { useNow } from "../../hooks/use-now"
import { useRequiredParam } from "../../hooks/use-required-param"
import { useDecideToolCall, useToolCall } from "../../hooks/use-tool-calls"
import { useTools } from "../../hooks/use-tools"
import type { ToolCallDetail, ToolInfo } from "../../lib/api"
import { formatCountdown } from "../../lib/format"
import {
  ArgumentsEditor,
  changedArguments,
  type Arguments,
} from "./arguments-editor"
import {
  ToolCallArguments,
  ToolCallResult,
} from "../../components/tool-call-arguments"
import { useDashboardConfig } from "../../config"
import type { ToolCall } from "../../lib/api"
import {
  approveLabel,
  ToolChangeAlert,
  type ToolChange,
} from "./tool-change-alert"

export function OutboxItemPage() {
  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        className="self-start"
        render={<Link to="/outbox" />}
        nativeButton={false}
      >
        <ArrowLeftIcon />
        Outbox
      </Button>
      <OutboxItemContent />
    </>
  )
}

function OutboxItemContent() {
  const call = useToolCall(useRequiredParam("id"))
  const tools = useTools()
  // The tool as the call knows it (as it was when queued, while queued),
  // else as the server lists it now.
  const tool =
    call.data?.tool_info ??
    tools.data?.find((tool) => tool.name === call.data?.tool)

  if (call.isPending) {
    return <Skeleton className="h-96 w-full" />
  }
  if (call.isError) {
    return <ErrorAlert title="Couldn't load this request" error={call.error} />
  }
  const title = tool?.title ?? call.data.tool

  return (
    <>
      <PageHeader
        title={title}
        description={
          <>
            {call.data.session_name} · <code>{call.data.tool}</code> ·{" "}
            <RelativeTime value={call.data.created_at} />
          </>
        }
        actions={<ToolCallStatusBadge status={call.data.status} />}
      />
      {call.data.editable_arguments ? (
        // Keyed so a different call starts from its own arguments.
        <ReviewCard
          key={call.data.id}
          call={call.data}
          tool={tool}
          original={call.data.editable_arguments}
        />
      ) : (
        <OutcomeCard call={call.data} />
      )}
    </>
  )
}

function ReviewCard({
  call,
  tool,
  original,
}: {
  call: ToolCallDetail
  tool: ToolInfo | undefined
  original: Arguments
}) {
  const now = useNow()
  const approve = useDecideToolCall("approve")
  const discard = useDecideToolCall("discard")
  const [draft, setDraft] = useState(original)
  const [invalid, setInvalid] = useState<ReadonlySet<string>>(new Set())
  const deciding = approve.isPending || discard.isPending
  const change: ToolChange = call.tool_removed
    ? "removed"
    : call.tool_changed
      ? "changed"
      : null
  const edits = changedArguments(original, draft)
  const edited = Object.keys(edits).length > 0
  // Only a hint: the server decides whether the call has expired.
  const msLeft = call.outbox_expires_at
    ? Date.parse(call.outbox_expires_at) - now
    : null

  const setFieldInvalid = (key: string, isInvalid: boolean) =>
    setInvalid((current) => {
      const next = new Set(current)
      if (isInvalid) {
        next.add(key)
      } else {
        next.delete(key)
      }
      return next
    })

  return (
    <WithAside call={call} arguments={draft}>
      <Card>
        <CardHeader>
          <CardTitle>Review the request</CardTitle>
          <CardDescription>
            Change anything before approving; the agent is told what actually
            ran.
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
          <ToolChangeAlert
            change={change}
            queued={call.tool_info}
            current={call.current_tool_info}
          />
          <ArgumentsEditor
            tool={tool}
            toolName={call.tool}
            original={original}
            value={draft}
            onChange={setDraft}
            onInvalidChange={setFieldInvalid}
          />
        </CardContent>
        <CardFooter className="gap-2 flex-wrap">
          <Button
            variant={change === "changed" ? "destructive" : "default"}
            disabled={deciding || invalid.size > 0 || change === "removed"}
            onClick={() =>
              approve.mutate({
                id: call.id,
                arguments: edited ? edits : undefined,
                // The warning above is in view, so this is the user's go.
                acknowledge_changes: change === "changed",
              })
            }
          >
            {approveLabel(change, edited)}
          </Button>
          <Button
            variant="outline"
            disabled={deciding}
            onClick={() => discard.mutate({ id: call.id })}
          >
            Discard
          </Button>
          {edited && (
            <Button
              variant="ghost"
              className="ml-auto"
              disabled={deciding}
              onClick={() => {
                setDraft(original)
                setInvalid(new Set())
              }}
            >
              <RotateCcwIcon />
              Undo edits
            </Button>
          )}
        </CardFooter>
      </Card>
    </WithAside>
  )
}

/** The page's card, with the service's aside for the tool beside it on
 * wide screens. */
function WithAside({
  call,
  arguments: args,
  children,
}: {
  call: ToolCall
  arguments: Arguments
  children: ReactNode
}) {
  const renderer = useDashboardConfig().toolCalls?.[call.tool]
  const Aside = renderer?.aside
  if (!Aside || renderer.hasAside?.(call, args) === false) {
    return children
  }
  return (
    <div className="gap-6 xl:grid-cols-[minmax(0,1fr)_20rem] grid items-start">
      {children}
      <div className="xl:sticky xl:top-4 xl:max-h-[calc(100svh-2rem)] xl:overflow-y-auto">
        <Aside call={call} arguments={args} />
      </div>
    </div>
  )
}

/** A call that has left the outbox: what ran, and how it ended. */
function OutcomeCard({ call }: { call: ToolCallDetail }) {
  return (
    <WithAside call={call} arguments={call.arguments}>
      <Card>
        <CardHeader>
          <CardTitle>{outcomeTitle(call)}</CardTitle>
          {call.error && <CardDescription>{call.error}</CardDescription>}
        </CardHeader>
        <CardContent className="gap-4 flex flex-col">
          <section className="gap-2 flex flex-col">
            <h2 className="text-sm font-medium">
              {call.original_arguments
                ? "Arguments, as you edited them"
                : "Arguments"}
            </h2>
            <ToolCallArguments call={call} />
          </section>
          {call.original_arguments && (
            <section className="gap-2 flex flex-col">
              <h2 className="text-sm font-medium">The agent's arguments</h2>
              <ToolCallArguments
                call={call}
                arguments={call.original_arguments}
              />
            </section>
          )}
          {call.result !== null && (
            <section className="gap-2 flex flex-col">
              <h2 className="text-sm font-medium">Result</h2>
              <ToolCallResult call={call} />
            </section>
          )}
        </CardContent>
      </Card>
    </WithAside>
  )
}

function outcomeTitle(call: ToolCallDetail): string {
  switch (call.status) {
    case "queued":
      return "This request can no longer be edited"
    case "running":
      return "Approved, running…"
    case "ok":
      return "Approved and done"
    case "error":
      return "Approved, but it failed"
    case "denied":
      return "Approved, but the connection's permissions refused it"
    case "discarded":
      return "Discarded"
    case "expired":
      return "Expired before you decided"
  }
}
