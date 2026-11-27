import { useState } from "react"

import {
  Field,
  FieldContent,
  FieldDescription,
  FieldError,
  FieldGroup,
  FieldLabel,
} from "../../components/ui/field"
import { Input } from "../../components/ui/input"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select"
import { Switch } from "../../components/ui/switch"
import { Textarea } from "../../components/ui/textarea"
import { useDashboardConfig, type ArgumentFieldProps } from "../../config"
import type { ToolInfo } from "../../lib/api"
import { formatJson } from "../../lib/format"

export type Arguments = Record<string, unknown>

/** What the tool's JSON Schema says about one argument. */
type PropertySchema = {
  type?: string | string[]
  title?: string
  description?: string
  enum?: unknown[]
  const?: unknown
  maxLength?: number
  $ref?: string
  anyOf?: PropertySchema[]
  oneOf?: PropertySchema[]
  allOf?: PropertySchema[]
}

type FieldKind =
  "text" | "long-text" | "number" | "boolean" | "enum" | "json" | "read-only"

/** Strings longer than this are edited in a text area. */
const LONG_TEXT_CHARS = 80

/** Schemas nested deeper than this are left as they are. */
const MAX_SCHEMA_DEPTH = 8

function schemaOf(tool: ToolInfo | undefined, key: string): PropertySchema {
  const root = tool?.input_schema
  const properties = root?.properties as
    Record<string, PropertySchema> | undefined
  return resolve(root, properties?.[key] ?? {}, 0)
}

/** `schema` without the keys that combine or point at other schemas. */
function own(schema: PropertySchema): PropertySchema {
  const rest = { ...schema }
  delete rest.$ref
  delete rest.anyOf
  delete rest.oneOf
  delete rest.allOf
  return rest
}

/** The definition a local `$ref` (`#/$defs/…` or `#/definitions/…`) names. */
function lookup(
  root: Record<string, unknown> | undefined,
  ref: string
): PropertySchema | undefined {
  const match = /^#\/(\$defs|definitions)\/([^/]+)$/.exec(ref)
  if (!match || !root) return undefined
  const defs = root[match[1]] as Record<string, PropertySchema> | undefined
  const name = decodeURIComponent(match[2])
    .replaceAll("~1", "/")
    .replaceAll("~0", "~")
  return defs?.[name]
}

function isNull(schema: PropertySchema): boolean {
  const types = typesOf(schema)
  return (
    (types.length === 1 && types[0] === "null") ||
    (schema.const === null && types.length <= 1)
  )
}

/**
 * The schema of one argument as the editor reads it: local `$ref`s (where
 * schemars puts enums) followed, an `Option`'s `anyOf` with `null` reduced
 * to the other schema, and `oneOf`/`anyOf` of string constants (documented
 * enum variants) read as an `enum`. The argument's own title and
 * description win over the definition's.
 */
function resolve(
  root: Record<string, unknown> | undefined,
  schema: PropertySchema,
  depth: number
): PropertySchema {
  if (depth > MAX_SCHEMA_DEPTH) return schema
  let resolved = schema
  if (schema.$ref) {
    const target = lookup(root, schema.$ref)
    if (target) {
      resolved = { ...resolve(root, target, depth + 1), ...own(schema) }
    }
  }
  if (resolved.allOf?.length === 1) {
    resolved = {
      ...resolve(root, resolved.allOf[0], depth + 1),
      ...own(resolved),
    }
  }
  const alternatives = resolved.anyOf ?? resolved.oneOf
  if (!alternatives) return resolved
  const options = alternatives
    .map((option) => resolve(root, option, depth + 1))
    .filter((option) => !isNull(option))
  const values = options.flatMap((option) =>
    option.const !== undefined ? [option.const] : (option.enum ?? [undefined])
  )
  if (values.length > 0 && values.every((v) => typeof v === "string")) {
    return { ...own(resolved), type: "string", enum: values }
  }
  if (options.length === 1) {
    return { ...options[0], ...own(resolved) }
  }
  return resolved
}

function typesOf(schema: PropertySchema): string[] {
  return Array.isArray(schema.type)
    ? schema.type
    : schema.type
      ? [schema.type]
      : []
}

/** How a field is edited: from the tool's hints, its schema, then its value. */
function kindOf(
  tool: ToolInfo | undefined,
  key: string,
  value: unknown
): FieldKind {
  const ui = tool?.ui
  if (ui?.readonly?.includes(key)) return "read-only"
  if (ui?.multiline?.includes(key)) return "long-text"
  const schema = schemaOf(tool, key)
  const types = typesOf(schema)
  if (schema.enum?.every((option) => typeof option === "string")) return "enum"
  if (types.includes("boolean") || typeof value === "boolean") return "boolean"
  if (
    types.includes("integer") ||
    types.includes("number") ||
    typeof value === "number"
  ) {
    return "number"
  }
  if (types.includes("string") || typeof value === "string") {
    const long =
      (schema.maxLength ?? Infinity) > LONG_TEXT_CHARS &&
      typeof value === "string" &&
      (value.length > LONG_TEXT_CHARS || value.includes("\n"))
    return long ? "long-text" : "text"
  }
  return "json"
}

/** The top-level arguments that differ from the agent's. */
export function changedArguments(original: Arguments, draft: Arguments) {
  return Object.fromEntries(
    Object.entries(draft).filter(
      ([key, value]) => JSON.stringify(value) !== JSON.stringify(original[key])
    )
  )
}

type ArgumentsEditorProps = {
  tool: ToolInfo | undefined
  toolName: string
  original: Arguments
  value: Arguments
  onChange: (value: Arguments) => void
  /** Fields whose input doesn't parse yet; approving waits for them. */
  onInvalidChange: (key: string, invalid: boolean) => void
}

/**
 * A form over a call's arguments, one field per argument, chosen from the
 * tool's schema and hints. Services replace single fields, or the whole
 * editor, through `toolCalls` in the dashboard config.
 */
export function ArgumentsEditor({
  tool,
  toolName,
  original,
  value,
  onChange,
  onInvalidChange,
}: ArgumentsEditorProps) {
  const config = useDashboardConfig()
  const custom = config.toolCalls?.[toolName]
  const hidden = new Set(tool?.ui?.hidden ?? [])

  return (
    <FieldGroup>
      {Object.keys(original)
        .filter((key) => !hidden.has(key))
        .map((key) => {
          const schema = schemaOf(tool, key)
          const changed =
            JSON.stringify(value[key]) !== JSON.stringify(original[key])
          const props: ArgumentFieldProps = {
            id: `argument-${key}`,
            name: key,
            value: value[key],
            arguments: value,
            original: original[key],
            changed,
            label: (
              <FieldLabel htmlFor={`argument-${key}`}>
                {schema.title ?? key}
                {changed && (
                  <span className="text-xs text-primary">edited</span>
                )}
              </FieldLabel>
            ),
            description: schema.description,
            onChange: (next) => onChange({ ...value, [key]: next }),
            onInvalidChange: (invalid) => onInvalidChange(key, invalid),
          }
          const Custom = custom?.fields?.[key]
          return Custom ? (
            <Custom key={key} {...props} />
          ) : (
            <ArgumentField
              key={key}
              {...props}
              kind={kindOf(tool, key, original[key])}
              options={schema.enum as string[] | undefined}
            />
          )
        })}
    </FieldGroup>
  )
}

function ArgumentField(
  props: ArgumentFieldProps & { kind: FieldKind; options?: string[] }
) {
  const { id, kind, value, label, description, onChange } = props
  const hint = description && <FieldDescription>{description}</FieldDescription>

  switch (kind) {
    case "boolean":
      return (
        <Field orientation="horizontal">
          <FieldContent>
            {label}
            {hint}
          </FieldContent>
          <Switch
            id={id}
            checked={value === true}
            onCheckedChange={(checked) => onChange(checked)}
          />
        </Field>
      )
    case "enum": {
      const options = (props.options ?? []).map((option) => ({
        value: option,
        label: option,
      }))
      return (
        <Field>
          {label}
          <Select
            items={options}
            value={typeof value === "string" ? value : null}
            onValueChange={(next) => next && onChange(next)}
          >
            <SelectTrigger id={id} className="max-w-xs w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {options.map((option) => (
                <SelectItem key={option.value} value={option.value}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {hint}
        </Field>
      )
    }
    case "long-text":
      return (
        <Field>
          {label}
          <Textarea
            id={id}
            value={typeof value === "string" ? value : ""}
            className="min-h-32"
            onChange={(event) =>
              onChange(
                event.target.value === "" && value === null
                  ? null
                  : event.target.value
              )
            }
          />
          {hint}
        </Field>
      )
    case "text":
      return (
        <Field>
          {label}
          <Input
            id={id}
            value={String(value ?? "")}
            onChange={(event) =>
              onChange(
                event.target.value === "" && value === null
                  ? null
                  : event.target.value
              )
            }
          />
          {hint}
        </Field>
      )
    case "number":
      return (
        <Field>
          {label}
          <Input
            id={id}
            type="number"
            className="max-w-xs"
            value={typeof value === "number" ? value : ""}
            onChange={(event) =>
              onChange(
                event.target.value === "" ? null : Number(event.target.value)
              )
            }
          />
          {hint}
        </Field>
      )
    case "read-only":
      return (
        <Field>
          {label}
          <Input
            id={id}
            value={typeof value === "string" ? value : formatJson(value)}
            disabled
          />
          <FieldDescription>This can't be edited.</FieldDescription>
        </Field>
      )
    case "json":
      return <JsonField {...props} />
  }
}

/** Any other value, edited as JSON. */
export function JsonField({
  id,
  value,
  label,
  description,
  onChange,
  onInvalidChange,
}: ArgumentFieldProps) {
  const [text, setText] = useState(() => formatJson(value))
  const [error, setError] = useState<string | null>(null)

  return (
    <Field data-invalid={error !== null}>
      {label}
      <Textarea
        id={id}
        value={text}
        className="font-mono"
        aria-invalid={error !== null}
        onChange={(event) => {
          setText(event.target.value)
          try {
            onChange(JSON.parse(event.target.value))
            setError(null)
            onInvalidChange(false)
          } catch {
            setError("Not valid JSON")
            onInvalidChange(true)
          }
        }}
      />
      {description && <FieldDescription>{description}</FieldDescription>}
      {error && <FieldError>{error}</FieldError>}
    </Field>
  )
}
