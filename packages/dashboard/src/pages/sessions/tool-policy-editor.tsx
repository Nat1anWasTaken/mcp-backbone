import { useId } from "react"
import { Toggle } from "@base-ui/react/toggle"
import { ToggleGroup } from "@base-ui/react/toggle-group"
import { cn } from "cn"

import { Badge } from "../../components/ui/badge"
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldGroup,
  FieldLegend,
  FieldSet,
  FieldTitle,
} from "../../components/ui/field"
import { useDashboardConfig } from "../../config"
import type {
  SessionTool,
  ToolAction,
  ToolClass,
  ToolInfo,
  ToolPolicy,
} from "../../lib/api"
import { toolClass } from "../../lib/tool-policy"

const ACTION_LABELS: Record<ToolAction, string> = {
  allow: "Allow",
  outbox: "Outbox",
  deny: "Deny",
}

const ACTIONS = Object.keys(ACTION_LABELS) as ToolAction[]

/** The toggle that stands for "no action of its own". */
const INHERIT = "default"

export type ToolActionSelectProps = {
  /** Null when inheriting `inherited`. */
  value: ToolAction | null
  onChange: (value: ToolAction | null) => void
  /** Offers "Default (…)" for null, naming the action it stands for. */
  inherited?: ToolAction
  /** Whether the server has an outbox; without one, "Outbox" is only
   * offered while it is the value. */
  outbox: boolean
  disabled?: boolean
  className?: string
  "aria-label"?: string
  "aria-labelledby"?: string
}

/** Allow, Outbox or Deny as a segmented choice, with an optional default. */
export function ToolActionSelect({
  value,
  onChange,
  inherited,
  outbox,
  disabled,
  className,
  ...aria
}: ToolActionSelectProps) {
  const current = value ?? INHERIT
  const options = [
    ...(inherited
      ? [{ value: INHERIT, label: `Default (${ACTION_LABELS[inherited]})` }]
      : []),
    ...ACTIONS.filter(
      (action) => action !== "outbox" || outbox || value === "outbox"
    ).map((action) => ({ value: action, label: ACTION_LABELS[action] })),
  ]

  return (
    <ToggleGroup
      {...aria}
      value={[current]}
      onValueChange={([next]) => {
        // Pressing the pressed toggle unpresses it; keep the value instead.
        if (next !== undefined && next !== current) {
          onChange(next === INHERIT ? null : (next as ToolAction))
        }
      }}
      disabled={disabled}
      className={cn(
        "h-8 inline-flex w-fit shrink-0 items-center rounded-lg bg-muted p-[3px] text-muted-foreground",
        className
      )}
    >
      {options.map((option) => (
        <Toggle
          key={option.value}
          value={option.value}
          className="px-2 text-xs font-medium data-pressed:shadow-sm h-full rounded-md border border-transparent whitespace-nowrap text-foreground/60 transition-all outline-none hover:text-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50 data-pressed:bg-background data-pressed:text-foreground dark:text-muted-foreground dark:data-pressed:border-input dark:data-pressed:bg-input/30 dark:data-pressed:text-foreground"
        >
          {option.label}
        </Toggle>
      ))}
    </ToggleGroup>
  )
}

/** The group a tool is listed under: its own, or what it does. */
export function groupOf(tool: ToolInfo): string {
  return tool.group ?? (tool.kind === "read" ? "Read" : "Write")
}

/** Tools by group, in the order the list has each group's first tool. */
export function useToolGroups(tools: ToolInfo[]) {
  const config = useDashboardConfig()
  return [...new Set(tools.map(groupOf))].map((group) => ({
    group,
    label: config.toolGroups?.[group] ?? group,
    tools: tools.filter((tool) => groupOf(tool) === group),
  }))
}

/** Badges for what a tool does. */
export function ToolKindBadges({ tool }: { tool: ToolInfo }) {
  return (
    <>
      <Badge variant={tool.kind === "write" ? "outline" : "secondary"}>
        {tool.kind === "write" ? "Write" : "Read"}
      </Badge>
      {tool.destructive && <Badge variant="destructive">Destructive</Badge>}
    </>
  )
}

const CLASSES: { value: ToolClass; label: string; description: string }[] = [
  { value: "read", label: "Read", description: "Tools that only read." },
  {
    value: "write",
    label: "Write",
    description: "Tools that change something.",
  },
  {
    value: "destructive",
    label: "Destructive",
    description: "Writes that remove or replace something for good.",
  },
]

export type ToolPolicyEditorProps = {
  value: ToolPolicy
  onChange: (value: ToolPolicy) => void
  /** The tools to list, e.g. from `useTools()`. */
  tools: ToolInfo[]
  /** Whether the server has an outbox (`useFeatures().outbox`). */
  outbox: boolean
  /** What actually happens with each tool, e.g. from `useSessionTools()`;
   * shown beside it when given. */
  effective?: SessionTool[]
  disabled?: boolean
}

/** Defaults by kind and an action per tool. Tools the policy names that
 * are not in `tools` are kept as they are. */
export function ToolPolicyEditor({
  value,
  onChange,
  tools,
  outbox,
  effective,
  disabled,
}: ToolPolicyEditorProps) {
  const id = useId()
  const groups = useToolGroups(tools)

  function setDefault(kind: ToolClass, action: ToolAction) {
    onChange({ ...value, defaults: { ...value.defaults, [kind]: action } })
  }

  function setTool(name: string, action: ToolAction | null) {
    const next = { ...value.tools }
    if (action) {
      next[name] = action
    } else {
      delete next[name]
    }
    onChange({ ...value, tools: next })
  }

  return (
    <FieldGroup>
      <FieldSet>
        <FieldLegend variant="label">Defaults by kind</FieldLegend>
        <FieldDescription>
          For every tool without its own action, including tools added later.
        </FieldDescription>
        <FieldGroup className="gap-4">
          {CLASSES.map((kind) => {
            const labelId = `${id}-default-${kind.value}`
            return (
              <Field key={kind.value} orientation="responsive">
                <FieldContent>
                  <FieldTitle id={labelId}>{kind.label}</FieldTitle>
                  <FieldDescription>{kind.description}</FieldDescription>
                </FieldContent>
                <ToolActionSelect
                  aria-labelledby={labelId}
                  value={value.defaults[kind.value]}
                  onChange={(action) =>
                    action && setDefault(kind.value, action)
                  }
                  outbox={outbox}
                  disabled={disabled}
                />
              </Field>
            )
          })}
        </FieldGroup>
      </FieldSet>
      {groups.map(({ group, label, tools: groupTools }) => (
        <FieldSet key={group}>
          <FieldLegend variant="label">{label}</FieldLegend>
          <FieldGroup className="gap-4">
            {groupTools.map((tool) => {
              const labelId = `${id}-tool-${tool.name}`
              const now = effective?.find((item) => item.name === tool.name)
              return (
                <Field key={tool.name} orientation="responsive">
                  <FieldContent>
                    <FieldTitle id={labelId}>
                      {tool.title}
                      <ToolKindBadges tool={tool} />
                    </FieldTitle>
                    <FieldDescription className="line-clamp-2">
                      <code className="text-xs">{tool.name}</code> ·{" "}
                      {tool.description}
                    </FieldDescription>
                  </FieldContent>
                  <div className="gap-2 flex shrink-0 flex-wrap items-center">
                    {now && <EffectiveActionBadge tool={now} />}
                    <ToolActionSelect
                      aria-labelledby={labelId}
                      value={value.tools[tool.name] ?? null}
                      inherited={value.defaults[toolClass(tool)]}
                      onChange={(action) => setTool(tool.name, action)}
                      outbox={outbox}
                      disabled={disabled}
                    />
                  </div>
                </Field>
              )
            })}
          </FieldGroup>
        </FieldSet>
      ))}
    </FieldGroup>
  )
}

/** What happens with a session's calls of the tool, and why when it is not
 * what the policy says. */
export function EffectiveActionBadge({ tool }: { tool: SessionTool }) {
  if (tool.outbox_unavailable) {
    return <Badge variant="destructive">Blocked: no outbox</Badge>
  }
  switch (tool.action) {
    case "allow":
      return <Badge variant="secondary">Runs</Badge>
    case "outbox":
      return <Badge variant="outline">Waits in the outbox</Badge>
    case "deny":
      return (
        <Badge variant="destructive">
          {tool.source === "read_only"
            ? "Blocked: read-only"
            : tool.source === "disabled"
              ? "Blocked: disabled"
              : "Blocked"}
        </Badge>
      )
  }
}
