import { StrictMode, type ReactNode } from "react"
import { createRoot } from "react-dom/client"
import { QueryClientProvider } from "@tanstack/react-query"
import { createBrowserRouter, Navigate, type RouteObject } from "react-router"
import { RouterProvider } from "react-router/dom"

import { AppLayout } from "./components/app-layout"
import { ThemeProvider } from "./components/theme-provider"
import { Toaster } from "./components/ui/sonner"
import { TooltipProvider } from "./components/ui/tooltip"
import {
  ConfigProvider,
  resolveConfig,
  type DashboardConfig,
  type ResolvedConfig,
} from "./config"
import { api, type Meta } from "./lib/api"
import { registerServiceWorker } from "./lib/push"
import { queryClient } from "./lib/query-client"
import { ActivityPage } from "./pages/activity/activity-page"
import { ConnectPage } from "./pages/connect/connect-page"
import { ConsentPage } from "./pages/consent/consent-page"
import { LoginPage } from "./pages/login-page"
import { OutboxItemPage } from "./pages/outbox/outbox-item-page"
import { OutboxPage } from "./pages/outbox/outbox-page"
import { OverviewPage } from "./pages/overview/overview-page"
import { SessionDetailPage } from "./pages/sessions/session-detail-page"
import { SessionsPage } from "./pages/sessions/sessions-page"
import { VERSION } from "./version"

/** Wraps `children` in everything a dashboard page needs. */
function Providers({
  config,
  children,
}: {
  config: ResolvedConfig
  children: ReactNode
}) {
  return (
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <ConfigProvider config={config}>
          <TooltipProvider>{children}</TooltipProvider>
          <Toaster />
        </ConfigProvider>
      </QueryClientProvider>
    </ThemeProvider>
  )
}

/** The dashboard's routes, the service's included. */
export function dashboardRoutes(config: DashboardConfig): RouteObject[] {
  return [
    { path: "/login", element: <LoginPage /> },
    { path: "/consent/:id", element: <ConsentPage /> },
    ...(config.publicRoutes ?? []),
    {
      element: <AppLayout />,
      children: [
        { index: true, element: <OverviewPage /> },
        { path: "sessions", element: <SessionsPage /> },
        { path: "sessions/:id", element: <SessionDetailPage /> },
        { path: "outbox", element: <OutboxPage />, handle: { wide: true } },
        {
          path: "outbox/:id",
          element: <OutboxItemPage />,
          handle: { wide: true },
        },
        { path: "activity", element: <ActivityPage /> },
        { path: "connect", element: <ConnectPage /> },
        ...(config.routes ?? []),
        { path: "*", element: <Navigate to="/" replace /> },
      ],
    },
  ]
}

/** Builds the dashboard for `config`; render `element` anywhere. */
export function createDashboard(config: DashboardConfig) {
  const resolved = resolveConfig(config)
  const router = createBrowserRouter(dashboardRoutes(resolved))
  const element = (
    <Providers config={resolved}>
      <RouterProvider router={router} />
    </Providers>
  )
  return { router, element, config: resolved }
}

/**
 * Renders the dashboard into `#root` (or `container`). Registers the
 * service worker when the server has Web Push, and warns in the console
 * when this package's version differs from the server's backbone.
 */
export function mountDashboard(
  config: DashboardConfig,
  container: Element | null = document.getElementById("root")
) {
  if (!container) {
    throw new Error("mountDashboard: no container to render into")
  }
  const dashboard = createDashboard(config)
  createRoot(container).render(<StrictMode>{dashboard.element}</StrictMode>)
  void queryClient
    .fetchQuery({
      queryKey: ["meta"],
      queryFn: () => api.get<Meta>("/api/meta"),
      staleTime: Infinity,
    })
    .then((meta) => {
      if (meta.features.push) {
        registerServiceWorker((path) => void dashboard.router.navigate(path))
      }
      warnOnVersionSkew(meta.backbone_version)
    })
    .catch(() => {})
  return dashboard
}

function warnOnVersionSkew(server: string) {
  const [ours, theirs] = [VERSION, server].map((v) =>
    v.split(".").slice(0, 2).join(".")
  )
  if (ours !== theirs) {
    console.warn(
      `mcp-backbone-dashboard ${VERSION} runs against an mcp-backbone ${server} server; update them together.`
    )
  }
}
