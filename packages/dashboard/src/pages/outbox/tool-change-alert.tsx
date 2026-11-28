import { CircleAlertIcon, TriangleAlertIcon } from "lucide-react"

import { Alert, AlertDescription, AlertTitle } from "../../components/ui/alert"
import type { ToolInfo } from "../../lib/api"

/** What became of a queued call's tool since the agent called it. */
export type ToolChange = "changed" | "removed" | null

/** Says that a queued call's tool changed or is gone; nothing otherwise.
 * Given the tool as it was queued and as it is now, it says what changed in
 * how the tool describes itself. */
export function ToolChangeAlert({
  change,
  queued,
  current,
}: {
  change: ToolChange
  queued?: ToolInfo | null
  current?: ToolInfo | null
}) {
  switch (change) {
    case "changed": {
      const differences =
        current && queued ? describeChanges(queued, current) : []
      return (
        <Alert>
          <TriangleAlertIcon />
          <AlertTitle>This tool changed since the agent called it</AlertTitle>
          <AlertDescription>
            <p>
              It may now work differently. Check that the request still does
              what you expect before approving it.
            </p>
            {differences.length > 0 && (
              <ul className="mt-2 pl-4 list-disc">
                {differences.map((difference) => (
                  <li key={difference}>{difference}</li>
                ))}
              </ul>
            )}
          </AlertDescription>
        </Alert>
      )
    }
    case "removed":
      return (
        <Alert variant="destructive">
          <CircleAlertIcon />
          <AlertTitle>This tool is no longer available</AlertTitle>
          <AlertDescription>
            The request can't run anymore. You can only discard it.
          </AlertDescription>
        </Alert>
      )
    case null:
      return null
  }
}

/** The approve button's label. */
export function approveLabel(change: ToolChange, edited: boolean): string {
  if (change === "changed") {
    return "Approve anyway"
  }
  return edited ? "Approve with edits" : "Approve"
}

/** What changed between two versions of a tool, in a few words each. */
function describeChanges(queued: ToolInfo, current: ToolInfo): string[] {
  const changes: string[] = []
  if (
    queued.kind !== current.kind ||
    queued.destructive !== current.destructive
  ) {
    const what = (tool: ToolInfo) =>
      tool.kind === "read"
        ? "reads"
        : tool.destructive
          ? "destructive"
          : "writes"
    changes.push(
      `It was marked as ${what(queued)}, and is now ${what(current)}.`
    )
  }
  if (queued.description !== current.description) {
    changes.push(`Its description is now: ${current.description}`)
  }
  if (
    JSON.stringify(queued.input_schema) !== JSON.stringify(current.input_schema)
  ) {
    changes.push("The arguments it takes changed.")
  }
  return changes
}
