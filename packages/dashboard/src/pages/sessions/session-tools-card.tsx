import { useState } from "react"

import { ErrorAlert } from "../../components/error-alert"
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "../../components/ui/alert-dialog"
import { Button } from "../../components/ui/button"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "../../components/ui/card"
import { Checkbox } from "../../components/ui/checkbox"
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldGroup,
  FieldLabel,
  FieldSeparator,
  FieldSet,
  FieldTitle,
} from "../../components/ui/field"
import { Skeleton } from "../../components/ui/skeleton"
import { Switch } from "../../components/ui/switch"
import { useFeatures } from "../../hooks/use-meta"
import { useSessionTools, useUpdateSession } from "../../hooks/use-sessions"
import { useTools } from "../../hooks/use-tools"
import type { AgentSession, ToolInfo, ToolPolicy } from "../../lib/api"
import { policyFromLegacy } from "../../lib/tool-policy"
import {
  ToolKindBadges,
  ToolPolicyEditor,
  useToolGroups,
} from "./tool-policy-editor"

export function SessionToolsCard({
  session,
}: {
  session: AgentSession<unknown>
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Tools</CardTitle>
        <CardDescription>
          {session.tool_policy
            ? "What happens when this agent calls each tool."
            : "Which tools this agent may call."}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <SessionToolsContent session={session} />
      </CardContent>
    </Card>
  )
}

function SessionToolsContent({ session }: { session: AgentSession<unknown> }) {
  const tools = useTools()

  if (tools.isPending) {
    return <Skeleton className="h-40 w-full" />
  }
  if (tools.isError) {
    return <ErrorAlert title="Couldn't load tools" error={tools.error} />
  }
  return session.tool_policy ? (
    <PolicyTools
      session={session}
      policy={session.tool_policy}
      tools={tools.data}
    />
  ) : (
    <LegacyTools session={session} tools={tools.data} />
  )
}

function ReadOnlyNote({ session }: { session: AgentSession<unknown> }) {
  return (
    session.read_only && (
      <FieldDescription>
        Read-only is on, so write tools are blocked whatever is set here.
      </FieldDescription>
    )
  )
}

/** A session with an action per tool. */
function PolicyTools({
  session,
  policy,
  tools,
}: {
  session: AgentSession<unknown>
  policy: ToolPolicy
  tools: ToolInfo[]
}) {
  const features = useFeatures()
  const effective = useSessionTools(session.id)
  const update = useUpdateSession(session.id)
  const [confirming, setConfirming] = useState(false)

  return (
    <FieldGroup>
      <ReadOnlyNote session={session} />
      <ToolPolicyEditor
        value={policy}
        onChange={(next) => update.mutate({ tool_policy: next })}
        tools={tools}
        outbox={features.outbox}
        effective={effective.data}
      />
      <FieldSeparator />
      <Field orientation="horizontal">
        <FieldContent>
          <FieldTitle>Simple settings</FieldTitle>
          <FieldDescription>
            Only choose which tools the agent may call
            {features.outbox && ", and whether writes go to the outbox"}.
          </FieldDescription>
        </FieldContent>
        <AlertDialog open={confirming} onOpenChange={setConfirming}>
          <AlertDialogTrigger render={<Button variant="outline" />}>
            Switch back
          </AlertDialogTrigger>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Go back to simple settings?</AlertDialogTitle>
              <AlertDialogDescription>
                The actions set here are dropped. The tools checked before
                {features.outbox && " and the outbox switch"} apply again.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction
                onClick={() => {
                  update.mutate({ tool_policy: null })
                  setConfirming(false)
                }}
              >
                Switch back
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </Field>
    </FieldGroup>
  )
}

/** A session governed by `allowed_tools` and `use_outbox`. */
function LegacyTools({
  session,
  tools,
}: {
  session: AgentSession<unknown>
  tools: ToolInfo[]
}) {
  const features = useFeatures()
  const update = useUpdateSession(session.id)
  const groups = useToolGroups(tools)
  const allowed = session.allowed_tools
  const isAllowed = (name: string) => allowed === null || allowed.includes(name)

  function setAllTools(all: boolean) {
    // Turning "All tools" off starts from an explicit list of every tool.
    update.mutate({
      allowed_tools: all ? null : tools.map((tool) => tool.name),
    })
  }

  function setToolsAllowed(names: string[], value: boolean) {
    const current = allowed ?? []
    update.mutate({
      allowed_tools: value
        ? [...new Set([...current, ...names])]
        : current.filter((tool) => !names.includes(tool)),
    })
  }

  return (
    <FieldGroup>
      <Field orientation="horizontal">
        <FieldContent>
          <FieldLabel htmlFor="all-tools">All tools</FieldLabel>
          <FieldDescription>
            Includes tools added in future versions.
          </FieldDescription>
        </FieldContent>
        <Switch
          id="all-tools"
          checked={allowed === null}
          onCheckedChange={setAllTools}
        />
      </Field>
      <ReadOnlyNote session={session} />
      {groups.map(({ group, label, tools: groupTools }) => (
        <ToolGroupFieldSet
          key={group}
          group={group}
          label={label}
          tools={groupTools}
          isAllowed={isAllowed}
          editable={allowed !== null}
          readOnly={session.read_only}
          onChange={setToolsAllowed}
        />
      ))}
      <FieldSeparator />
      <Field orientation="horizontal">
        <FieldContent>
          <FieldTitle>Per-tool actions</FieldTitle>
          <FieldDescription>
            {features.outbox
              ? "Choose for each tool whether it runs, waits in your outbox, or is blocked."
              : "Choose for each tool whether it runs or is blocked."}{" "}
            Starts from the settings above.
          </FieldDescription>
        </FieldContent>
        <Button
          variant="outline"
          onClick={() =>
            update.mutate({
              tool_policy: policyFromLegacy(session, tools, features.outbox),
            })
          }
        >
          Switch
        </Button>
      </Field>
    </FieldGroup>
  )
}

type ToolGroupFieldSetProps = {
  group: string
  label: string
  tools: ToolInfo[]
  isAllowed: (name: string) => boolean
  editable: boolean
  readOnly: boolean
  onChange: (names: string[], allowed: boolean) => void
}

function ToolGroupFieldSet({
  group,
  label,
  tools,
  isAllowed,
  editable,
  readOnly,
  onChange,
}: ToolGroupFieldSetProps) {
  const names = tools.map((tool) => tool.name)
  const allowedCount = names.filter(isAllowed).length
  const groupId = `tool-group-${group}`

  return (
    <FieldSet aria-label={label}>
      <Field orientation="horizontal">
        <Checkbox
          id={groupId}
          checked={allowedCount === names.length}
          disabled={!editable}
          onCheckedChange={(checked) => onChange(names, checked)}
        />
        <FieldLabel htmlFor={groupId} className="font-semibold">
          {label}
        </FieldLabel>
        <span className="text-xs ml-auto text-muted-foreground tabular-nums">
          {allowedCount}/{names.length}
        </span>
      </Field>
      <FieldGroup className="gap-4 pl-6">
        {tools.map((tool) => {
          const id = `tool-${tool.name}`
          const blocked = readOnly && tool.kind === "write"
          return (
            <Field key={tool.name} orientation="horizontal">
              <Checkbox
                id={id}
                checked={isAllowed(tool.name)}
                disabled={!editable}
                onCheckedChange={(checked) => onChange([tool.name], checked)}
              />
              <FieldContent>
                <FieldLabel
                  htmlFor={id}
                  className={blocked ? "text-muted-foreground" : undefined}
                >
                  {tool.title}
                  <ToolKindBadges tool={tool} />
                </FieldLabel>
                <FieldDescription className="line-clamp-2">
                  <code className="text-xs">{tool.name}</code> ·{" "}
                  {tool.description}
                </FieldDescription>
              </FieldContent>
            </Field>
          )
        })}
      </FieldGroup>
    </FieldSet>
  )
}
