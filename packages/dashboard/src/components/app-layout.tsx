import { cn } from "cn"
import { Outlet, useMatches } from "react-router"

import { CircleAlertIcon, TriangleAlertIcon } from "lucide-react"

import { useDashboardConfig } from "../config"
import { useSignedInMe } from "../hooks/use-me"
import { linkHealth } from "../lib/link-health"
import { AppSidebar } from "./app-sidebar"
import { Alert, AlertAction, AlertDescription, AlertTitle } from "./ui/alert"
import { RequireAuth } from "./require-auth"
import { SidebarInset, SidebarProvider, SidebarTrigger } from "./ui/sidebar"

/** Routes with `handle: { wide: true }` get more room than the default. */
function useWide() {
  return useMatches().some(
    (match) => (match.handle as { wide?: boolean } | undefined)?.wide
  )
}

export function AppLayout() {
  const wide = useWide()

  return (
    <RequireAuth>
      <SidebarProvider>
        <AppSidebar />
        <SidebarInset>
          <header className="h-12 gap-2 px-4 flex items-center">
            <SidebarTrigger />
          </header>
          <div
            className={cn(
              "gap-6 p-4 md:p-6 flex w-full flex-col",
              wide ? "max-w-7xl" : "max-w-5xl"
            )}
          >
            <LinkBanner />
            <Outlet />
          </div>
        </SidebarInset>
      </SidebarProvider>
    </RequireAuth>
  )
}

/** Says so when the user's link needs attention: an error when it does not
 * work, a notice when it works but will not for long. */
function LinkBanner() {
  const config = useDashboardConfig()
  const health = linkHealth(config, useSignedInMe())
  if (health.ok && !health.title) {
    return null
  }
  return (
    <Alert variant={health.ok ? "default" : "destructive"}>
      {health.ok ? <TriangleAlertIcon /> : <CircleAlertIcon />}
      <AlertTitle>{health.title}</AlertTitle>
      {health.description && (
        <AlertDescription>{health.description}</AlertDescription>
      )}
      {health.action && <AlertAction>{health.action}</AlertAction>}
    </Alert>
  )
}
