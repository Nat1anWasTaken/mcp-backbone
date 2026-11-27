import { isValidElement, type ComponentType, type ReactNode } from "react"

import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "../components/ui/card"
import { useDashboardConfig, type Slot } from "../config"
import { cn } from "../lib/utils"

const COMPONENT_TYPES = new Set([
  Symbol.for("react.memo"),
  Symbol.for("react.forward_ref"),
  Symbol.for("react.lazy"),
])

function isComponent(slot: Slot): slot is ComponentType {
  if (typeof slot === "function") return true
  return (
    typeof slot === "object" &&
    slot !== null &&
    !isValidElement(slot) &&
    "$$typeof" in slot &&
    COMPONENT_TYPES.has(slot.$$typeof as symbol)
  )
}

/** Renders a slot: the node itself, or the component. */
export function renderSlot(slot: Slot): ReactNode {
  if (isComponent(slot)) {
    const Component = slot
    return <Component />
  }
  return slot
}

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

/** A centered card with the service's logo and name, for sign-in steps.
 * `className` goes on the card, e.g. `max-w-md` for a wider one. */
export function LoginShell({
  description,
  footer,
  className,
  children,
}: {
  description?: Slot
  footer?: Slot
  className?: string
  children: ReactNode
}) {
  const config = useDashboardConfig()
  return (
    <div className="p-6 flex min-h-svh items-center justify-center">
      <Card className={cn("max-w-sm w-full", className)}>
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
          {description && (
            <CardDescription>{renderSlot(description)}</CardDescription>
          )}
        </CardHeader>
        <CardContent className="gap-4 flex flex-col">{children}</CardContent>
        {footer && (
          <CardFooter>
            <div className="text-xs text-muted-foreground">
              {renderSlot(footer)}
            </div>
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
