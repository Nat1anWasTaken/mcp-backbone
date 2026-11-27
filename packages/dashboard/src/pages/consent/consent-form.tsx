import { useState, type FormEvent } from "react"
import { TriangleAlertIcon } from "lucide-react"

import { ErrorAlert } from "../../components/error-alert"
import { Alert, AlertDescription, AlertTitle } from "../../components/ui/alert"
import { Avatar, AvatarFallback, AvatarImage } from "../../components/ui/avatar"
import { Button } from "../../components/ui/button"
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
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
import { Input } from "../../components/ui/input"
import { Spinner } from "../../components/ui/spinner"
import { Switch } from "../../components/ui/switch"
import { useDashboardConfig } from "../../config"
import { useSignedInMe } from "../../hooks/use-me"
import { useFeatures } from "../../hooks/use-meta"
import { useDecideOAuthRequest } from "../../hooks/use-oauth-request"
import type { OAuthRequest } from "../../lib/api"
import { linkHealth } from "../../lib/link-health"

type ConsentFormProps = {
  requestId: string
  request: OAuthRequest
}

export function ConsentForm({ requestId, request }: ConsentFormProps) {
  const config = useDashboardConfig()
  const me = useSignedInMe()
  const features = useFeatures()
  const health = linkHealth(config, me)
  const decide = useDecideOAuthRequest(requestId)
  const clientName = request.client_name ?? request.origin ?? "An AI agent"
  const existing = request.existing_session
  const [name, setName] = useState(existing?.name ?? clientName)
  const [readOnly, setReadOnly] = useState(
    existing?.read_only ?? config.consent?.readOnly ?? false
  )
  const [useOutbox, setUseOutbox] = useState(
    existing?.use_outbox ?? config.consent?.outbox ?? false
  )
  const Intro = config.consent?.intro

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    decide.mutate({
      approve: true,
      name: name.trim() || clientName,
      read_only: readOnly,
      ...(features.outbox && { use_outbox: useOutbox }),
    })
  }

  // Stay busy after success too: the browser is navigating to the client.
  const busy = decide.isPending || decide.isSuccess
  const approving = decide.variables?.approve

  return (
    <form onSubmit={handleSubmit}>
      <Card>
        <CardHeader>
          <Avatar size="lg">
            {request.logo_uri && <AvatarImage src={request.logo_uri} alt="" />}
            <AvatarFallback>
              {clientName.slice(0, 1).toUpperCase()}
            </AvatarFallback>
          </Avatar>
          <CardTitle>
            {clientName} wants to use your {config.name} account
          </CardTitle>
          <CardDescription>
            <ClientDetails request={request} />
          </CardDescription>
        </CardHeader>
        <CardContent className="gap-6 flex flex-col">
          {Intro && <Intro request={request} />}
          {!health.ok && (
            <Alert>
              <TriangleAlertIcon />
              <AlertTitle>{health.title}</AlertTitle>
              <AlertDescription>
                You can approve now, but the agent won't be able to do anything
                until you fix this on the dashboard.
                {health.description && <> {health.description}</>}
              </AlertDescription>
            </Alert>
          )}
          <FieldGroup>
            <Field>
              <FieldLabel htmlFor="consent-name">Session name</FieldLabel>
              <Input
                id="consent-name"
                value={name}
                onChange={(event) => setName(event.target.value)}
              />
              <FieldDescription>
                How this connection appears on the dashboard.
              </FieldDescription>
            </Field>
            <Field orientation="horizontal">
              <FieldContent>
                <FieldLabel htmlFor="consent-read-only">Read-only</FieldLabel>
                <FieldDescription>
                  {config.copy.readOnlyDescription} You can change this, and
                  limit tools, later.
                </FieldDescription>
              </FieldContent>
              <Switch
                id="consent-read-only"
                checked={readOnly}
                onCheckedChange={setReadOnly}
              />
            </Field>
            {features.outbox && (
              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel htmlFor="consent-outbox">
                    Use the outbox
                  </FieldLabel>
                  <FieldDescription>
                    Changes wait in your outbox until you approve them.
                  </FieldDescription>
                </FieldContent>
                <Switch
                  id="consent-outbox"
                  checked={useOutbox}
                  disabled={readOnly}
                  onCheckedChange={setUseOutbox}
                />
              </Field>
            )}
          </FieldGroup>
          {decide.isError && <ErrorAlert error={decide.error} />}
        </CardContent>
        <CardFooter className="gap-2 justify-end">
          <Button
            type="button"
            variant="outline"
            disabled={busy}
            onClick={() => decide.mutate({ approve: false })}
          >
            {busy && approving === false && <Spinner />}
            Deny
          </Button>
          <Button type="submit" disabled={busy}>
            {busy && approving === true && <Spinner />}
            Allow
          </Button>
        </CardFooter>
      </Card>
    </form>
  )
}

function ClientDetails({ request }: { request: OAuthRequest }) {
  const redirectHost =
    URL.parse(request.redirect_uri)?.host || request.redirect_uri

  return (
    <span className="gap-1 flex flex-col">
      {request.origin && <span>From {request.origin}</span>}
      {request.client_uri && (
        <a href={request.client_uri} target="_blank" rel="noreferrer">
          {request.client_uri}
        </a>
      )}
      <span>
        After you decide, you'll be sent to <strong>{redirectHost}</strong>.
      </span>
    </span>
  )
}
