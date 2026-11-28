// The dashboard of an mcp-backbone server.

export { createDashboard, dashboardRoutes, mountDashboard } from "./app"
export {
  useDashboardConfig,
  type ArgumentFieldProps,
  type Copy,
  type DashboardConfig,
  type IconComponent,
  type LinkHealth,
  type NavItem,
  type ResolvedConfig,
  type SessionCardProps,
  type Slot,
  type ToolCallRenderer,
} from "./config"
export { VERSION } from "./version"

// The API.
export * from "./lib/api"
export { queryClient } from "./lib/query-client"
export { MCP_URL } from "./lib/mcp-url"
export { defaultLinkHealth, linkHealth } from "./lib/link-health"
export {
  policyAction,
  policyFromLegacy,
  toolClass,
  usesOutbox,
} from "./lib/tool-policy"
export * from "./lib/format"

// Hooks.
export { meQueryKey, useLogout, useMe, useSignedInMe } from "./hooks/use-me"
export { useFeatures, useMeta } from "./hooks/use-meta"
export {
  sessionsQueryKey,
  useDeleteSession,
  useSession,
  useSessions,
  useSessionTools,
  useUpdateSession,
  type SessionPatch,
} from "./hooks/use-sessions"
export {
  isUnfinished,
  useDecideToolCall,
  useOutbox,
  useOutboxCount,
  useRecentToolCalls,
  useToolCall,
  useToolCallLog,
  type Decision,
  type ToolCallFilters,
} from "./hooks/use-tool-calls"
export { toolsQueryKey, useTools } from "./hooks/use-tools"
export {
  linksQueryKey,
  useDeleteLink,
  useLinkHealth,
  useLinks,
} from "./hooks/use-links"
export { useNow } from "./hooks/use-now"
export { useDebouncedValue } from "./hooks/use-debounced-value"
export { useRequiredParam } from "./hooks/use-required-param"

// Building blocks for the service's pages.
export { LoginShell, nextPath, renderSlot } from "./pages/login-page"
export { CountCard, McpUrlCard } from "./pages/overview/overview-page"
export { JsonField } from "./pages/outbox/arguments-editor"
export { SessionToolsCard } from "./pages/sessions/session-tools-card"
export {
  EffectiveActionBadge,
  ToolActionSelect,
  ToolPolicyEditor,
  type ToolActionSelectProps,
  type ToolPolicyEditorProps,
} from "./pages/sessions/tool-policy-editor"
export { LinkedAccountsCard } from "./components/linked-accounts-card"
export { CopyField } from "./components/copy-field"
export { ErrorAlert } from "./components/error-alert"
export { JsonBlock } from "./components/json-block"
export { PageHeader } from "./components/page-header"
export { RelativeTime } from "./components/relative-time"
export { ToolCallStatusBadge } from "./components/tool-call-status-badge"
export { defaultUserDisplay } from "./components/nav-user"

// The toaster the dashboard renders, for the service's own pages.
export { toast } from "sonner"
