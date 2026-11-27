import { useDashboardConfig } from "../config"
import type { ToolCall } from "../lib/api"
import { JsonBlock } from "./json-block"

/** A call's arguments, as the service renders them or as JSON. */
export function ToolCallArguments({
  call,
  arguments: args = call.arguments,
}: {
  call: ToolCall
  arguments?: Record<string, unknown>
}) {
  const Custom = useDashboardConfig().toolCalls?.[call.tool]?.arguments
  return Custom ? (
    <Custom call={call} arguments={args} />
  ) : (
    <JsonBlock value={args} />
  )
}

/** A call's result, as the service renders it or as JSON. */
export function ToolCallResult({ call }: { call: ToolCall }) {
  const Custom = useDashboardConfig().toolCalls?.[call.tool]?.result
  return Custom ? <Custom call={call} /> : <JsonBlock value={call.result} />
}
