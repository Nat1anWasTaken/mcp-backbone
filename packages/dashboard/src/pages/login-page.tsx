import type { ReactNode } from "react"

import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "../components/ui/card"
import { useDashboardConfig } from "../config"

/** The login page: the logo and name, and the service's sign-in. */
export function LoginPage() {
  const config = useDashboardConfig()
  const Login = config.login
  return (
    <LoginShell
      description={config.loginDescription}
      footer={config.loginFooter}
    >
      <Login />
    </LoginShell>
  )
}

/** A centered card with the service's logo and name, for sign-in steps. */
export function LoginShell({
  description,
  footer,
  children,
}: {
  description?: ReactNode
  footer?: ReactNode
  children: ReactNode
}) {
  const config = useDashboardConfig()
  return (
    <div className="p-6 flex min-h-svh items-center justify-center">
      <Card className="max-w-sm w-full">
        <CardHeader>
          <CardTitle className="gap-2 flex items-center">
            {config.logo && (
              <img
                src={config.logo}
                alt=""
                className={config.logoClassName ?? "size-8 rounded-md"}
              />
            )}
            {config.name} MCP
          </CardTitle>
          {description && <CardDescription>{description}</CardDescription>}
        </CardHeader>
        <CardContent className="gap-4 flex flex-col">{children}</CardContent>
        {footer && (
          <CardFooter>
            <p className="text-xs text-muted-foreground">{footer}</p>
          </CardFooter>
        )}
      </Card>
    </div>
  )
}

/** The `next` query parameter if it is a path on this site, else `/`. */
export function nextPath(search: URLSearchParams): string {
  const next = search.get("next") ?? "/"
  return next.startsWith("/") && !next.startsWith("//") && !next.includes("\\")
    ? next
    : "/"
}
