import { SendIcon } from "lucide-react"

import { ErrorAlert } from "../../components/error-alert"
import { NotificationsCard } from "../../components/notifications-card"
import { PageHeader } from "../../components/page-header"
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "../../components/ui/empty"
import { Skeleton } from "../../components/ui/skeleton"
import { useFeatures } from "../../hooks/use-meta"
import { useOutbox } from "../../hooks/use-tool-calls"
import { OutboxCard } from "./outbox-card"

export function OutboxPage() {
  return (
    <>
      <PageHeader
        title="Outbox"
        description="Write actions your agents queued, waiting for you to approve or discard them."
      />
      <QueuedCalls />
      {useFeatures().push && <NotificationsCard />}
    </>
  )
}

function QueuedCalls() {
  const queued = useOutbox()

  if (queued.isPending) {
    return <Skeleton className="h-48 w-full" />
  }
  if (queued.isError) {
    return <ErrorAlert title="Couldn't load the outbox" error={queued.error} />
  }
  if (queued.data.length === 0) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <SendIcon />
          </EmptyMedia>
          <EmptyTitle>Your outbox is empty</EmptyTitle>
          <EmptyDescription>
            Sessions with “Use the outbox” on queue their writes here instead of
            changing anything themselves.
          </EmptyDescription>
        </EmptyHeader>
      </Empty>
    )
  }
  return (
    <div className="gap-4 flex flex-col">
      {queued.data.map((call) => (
        <OutboxCard key={call.id} call={call} />
      ))}
    </div>
  )
}
