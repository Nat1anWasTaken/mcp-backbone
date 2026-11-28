import { cn } from "cn"
import { Outlet, useMatches } from "react-router"

import { CircleAlertIcon, TriangleAlertIcon } from "lucide-react"

import type { LinkHealth } from "../config"
import { useLinkHealth } from "../hooks/use-links"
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
            <LinkBanners />
            <Outlet />
          </div>
        </SidebarInset>
      </SidebarProvider>
    </RequireAuth>
  )
}

/** Says so when the user's links need attention: an error when one does
 * not work, a notice when it works but will not for long. */
function LinkBanners() {
  return useLinkHealth()
    .filter((health) => !health.ok || health.title)
    .map((health, i) => <LinkBanner key={i} health={health} />)
}

function LinkBanner({ health }: { health: LinkHealth }) {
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
