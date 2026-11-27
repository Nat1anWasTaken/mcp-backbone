import type { ReactNode } from "react"
import { Link } from "react-router"

import {
  ToolCallArguments,
  ToolCallResult,
} from "../../components/tool-call-arguments"
import { ToolCallStatusBadge } from "../../components/tool-call-status-badge"
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "../../components/ui/sheet"
import { Button } from "../../components/ui/button"
import type { ToolCall } from "../../lib/api"
import { formatDateTime, formatDuration } from "../../lib/format"

type ToolCallDetailsSheetProps = {
  call: ToolCall | null
  onClose: () => void
}

export function ToolCallDetailsSheet({
  call,
  onClose,
}: ToolCallDetailsSheetProps) {
  return (
    <Sheet open={call !== null} onOpenChange={(open) => !open && onClose()}>
      <SheetContent className="sm:max-w-lg">
        {call && <ToolCallDetails call={call} />}
      </SheetContent>
    </Sheet>
  )
}

function ToolCallDetails({ call }: { call: ToolCall }) {
  return (
    <>
      <SheetHeader>
        <SheetTitle>{call.tool}</SheetTitle>
        <SheetDescription>
          {call.session_name} · {formatDateTime(call.created_at)}
        </SheetDescription>
      </SheetHeader>
      <div className="gap-4 px-4 pb-4 flex flex-col overflow-y-auto">
        <div className="gap-2 flex flex-wrap items-center">
          <ToolCallStatusBadge status={call.status} />
          {call.duration_ms !== null && formatDuration(call.duration_ms)}
          {call.decided_at && (
            <span className="text-muted-foreground">
              decided {formatDateTime(call.decided_at)}
            </span>
          )}
          {call.outbox_expires_at && (
            <Button
              variant="link"
              size="sm"
              className="ml-auto"
              render={<Link to={`/outbox/${call.id}`} />}
              nativeButton={false}
            >
              Open in the outbox
            </Button>
          )}
        </div>
        <Section
          title={
            call.original_arguments
              ? "Arguments, as you edited them"
              : "Arguments"
          }
        >
          <ToolCallArguments call={call} />
        </Section>
        {call.original_arguments && (
          <Section title="The agent's arguments">
            <ToolCallArguments
              call={call}
              arguments={call.original_arguments}
            />
          </Section>
        )}
        {call.error !== null && <Section title="Error">{call.error}</Section>}
        {call.result !== null && (
          <Section title="Result">
            <ToolCallResult call={call} />
          </Section>
        )}
      </div>
    </>
  )
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="gap-2 flex flex-col">
      <h3 className="font-medium">{title}</h3>
      {children}
    </section>
  )
}
