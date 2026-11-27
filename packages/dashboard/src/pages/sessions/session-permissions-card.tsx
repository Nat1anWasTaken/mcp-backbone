import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "../../components/ui/card"
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldGroup,
  FieldLabel,
} from "../../components/ui/field"
import { Switch } from "../../components/ui/switch"
import { useDashboardConfig } from "../../config"
import { useFeatures } from "../../hooks/use-meta"
import { useUpdateSession, type SessionPatch } from "../../hooks/use-sessions"
import type { AgentSession } from "../../lib/api"
import { OutboxTtlField } from "./outbox-ttl-field"

type PermissionKey = keyof Pick<
  SessionPatch,
  "enabled" | "read_only" | "use_outbox"
>

export function SessionPermissionsCard({
  session,
}: {
  session: AgentSession<unknown>
}) {
  const config = useDashboardConfig()
  const features = useFeatures()
  const update = useUpdateSession(session.id)
  const permissions: {
    key: PermissionKey
    label: string
    description: string
  }[] = [
    {
      key: "enabled",
      label: "Enabled",
      description: "When off, the agent can't call any tool.",
    },
    {
      key: "read_only",
      label: "Read-only",
      description: `${config.copy.readOnlyDescription} Applies whatever the settings below say.`,
    },
    ...(features.outbox
      ? [
          {
            key: "use_outbox" as const,
            label: "Use the outbox",
            description:
              "Write tools go to your outbox, where you approve or discard them.",
          },
        ]
      : []),
  ]

  return (
    <Card>
      <CardHeader>
        <CardTitle>Permissions</CardTitle>
        <CardDescription>Changes apply to the next tool call.</CardDescription>
      </CardHeader>
      <CardContent>
        <FieldGroup>
          {permissions.map(({ key, label, description }) => {
            const id = `permission-${key}`
            return (
              <Field key={key} orientation="horizontal">
                <FieldContent>
                  <FieldLabel htmlFor={id}>{label}</FieldLabel>
                  <FieldDescription>{description}</FieldDescription>
                </FieldContent>
                <Switch
                  id={id}
                  checked={session[key]}
                  onCheckedChange={(checked) =>
                    update.mutate({ [key]: checked })
                  }
                />
              </Field>
            )
          })}
          {features.outbox && session.use_outbox && (
            <OutboxTtlField session={session} />
          )}
        </FieldGroup>
      </CardContent>
    </Card>
  )
}
