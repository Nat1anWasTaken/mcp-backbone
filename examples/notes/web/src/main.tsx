import { useState, type FormEvent } from "react"
import { useSearchParams } from "react-router"
import {
  api,
  ErrorAlert,
  mountDashboard,
  nextPath,
} from "@nat1anwastaken/mcp-backbone-dashboard"
import { Button } from "@nat1anwastaken/mcp-backbone-dashboard/ui/button"
import { Input } from "@nat1anwastaken/mcp-backbone-dashboard/ui/input"

import "./index.css"

/** The example's sign-in: any name will do. */
function Login() {
  const [search] = useSearchParams()
  const [name, setName] = useState("")
  const [error, setError] = useState<Error | null>(null)

  async function submit(event: FormEvent) {
    event.preventDefault()
    try {
      const { redirect_to } = await api.post<{ redirect_to: string }>(
        "/auth/notes",
        { name, next: nextPath(search) }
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
        aria-label="Your name"
        placeholder="Your name"
        value={name}
        onChange={(event) => setName(event.target.value)}
      />
      {error && <ErrorAlert error={error} />}
      <Button type="submit">Sign in</Button>
    </form>
  )
}

mountDashboard({
  name: "Notes",
  login: Login,
  loginDescription: "Sign in to choose which AI agents can use your notes.",
  consent: { outbox: true },
})
