import { useState, type FormEvent } from "react"
import { useSearchParams } from "react-router"
import {
  api,
  ErrorAlert,
  mountDashboard,
  nextPath,
} from "@nat1an/mcp-backbone-dashboard"
import { Button } from "@nat1an/mcp-backbone-dashboard/ui/button"
import { Input } from "@nat1an/mcp-backbone-dashboard/ui/input"

import "./index.css"

/** The login page's content: paste a {{service_name}} token. */
function Login() {
  const [search] = useSearchParams()
  const [token, setToken] = useState("")
  const [error, setError] = useState<Error | null>(null)

  async function submit(event: FormEvent) {
    event.preventDefault()
    try {
      const { redirect_to } = await api.post<{ redirect_to: string }>(
        "/auth/{{service_slug}}",
        { token, next: nextPath(search) }
      )
      // A full navigation: `next` may be a server route such as /oauth/authorize.
      window.location.assign(redirect_to)
    } catch (caught) {
      setError(caught as Error)
    }
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      <Input
        aria-label="{{service_name}} token"
        placeholder="{{service_name}} token"
        value={token}
        onChange={(event) => setToken(event.target.value)}
      />
      {error && <ErrorAlert error={error} />}
      <Button type="submit">Sign in</Button>
    </form>
  )
}

mountDashboard({
  name: "{{service_name}}",
  login: Login,
  loginDescription:
    "Sign in to choose which AI agents can use your {{service_name}} account.",
})
