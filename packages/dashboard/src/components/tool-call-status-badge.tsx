import type { ComponentProps } from "react"

import type { ToolCallStatus } from "../lib/api"
import { Badge } from "./ui/badge"

type BadgeVariant = ComponentProps<typeof Badge>["variant"]

export const TOOL_CALL_STATUSES: Record<
  ToolCallStatus,
  { label: string; variant: BadgeVariant }
> = {
  running: { label: "Running", variant: "outline" },
  ok: { label: "OK", variant: "secondary" },
  error: { label: "Error", variant: "destructive" },
  denied: { label: "Denied", variant: "destructive" },
  queued: { label: "In outbox", variant: "outline" },
  discarded: { label: "Discarded", variant: "outline" },
  expired: { label: "Expired", variant: "outline" },
}

export function ToolCallStatusBadge({ status }: { status: ToolCallStatus }) {
  const { label, variant } = TOOL_CALL_STATUSES[status]
  return <Badge variant={variant}>{label}</Badge>
}
