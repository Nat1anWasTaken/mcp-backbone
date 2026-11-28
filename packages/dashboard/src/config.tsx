import {
  createContext,
  useContext,
  type ComponentType,
  type ReactNode,
} from "react"
import type { RouteObject } from "react-router"

import type {
  AgentSession,
  KeyedLink,
  Me,
  OAuthRequest,
  ToolCall,
  User,
} from "./lib/api"

/** Something to render: a node, or a component (which may call hooks). */
export type Slot = ReactNode | ComponentType

/** An icon component, e.g. one of `lucide-react`'s (of any version). */
export type IconComponent = ComponentType<{ className?: string }>

/** A link in the sidebar. */
export type NavItem = {
  to: string
  label: string
  icon: IconComponent
  /** Only active on exactly `to`. */
  end?: boolean
  /** Rendered at the end of the item, e.g. a count. */
  badge?: ComponentType
}

/** How healthy the user's link is, for banners and the consent screen. */
export type LinkHealth = {
  /** False shows the banner; true with a title shows it as a notice. */
  ok: boolean
  title?: string
  description?: ReactNode
  /** E.g. a "Re-link" button, beside the banner's text. */
  action?: ReactNode
}

/** Renders parts of a tool call specially, by tool name. */
export type ToolCallRenderer = {
  /** Replaces the arguments' JSON in the outbox and the activity log. */
  arguments?: ComponentType<{
    call: ToolCall
    arguments: Record<string, unknown>
  }>
  /** Replaces the result's JSON in the activity log. */
  result?: ComponentType<{ call: ToolCall }>
  /** Replaces the outbox editor's field for these arguments. */
  fields?: Record<string, ComponentType<ArgumentFieldProps>>
  /** Shown beside the outbox editor on wide screens, e.g. a preview. */
  aside?: ComponentType<{ call: ToolCall; arguments: Record<string, unknown> }>
  /** Whether this call has an aside (default: whenever `aside` is set);
   * when false, the editor takes the whole width. */
  hasAside?: (call: ToolCall, args: Record<string, unknown>) => boolean
}

/** One argument in the outbox editor. */
export type ArgumentFieldProps = {
  id: string
  name: string
  value: unknown
  /** Every argument as edited so far. */
  arguments: Record<string, unknown>
  /** The agent's value. */
  original: unknown
  changed: boolean
  /** The field's label, marked when edited. */
  label: ReactNode
  /** From the tool's schema. */
  description?: string
  onChange: (value: unknown) => void
  /** Approving waits while any field says its input is invalid. */
  onInvalidChange: (invalid: boolean) => void
}

export type SessionCardProps<S = Record<string, unknown>> = {
  session: AgentSession<S>
}

/** Words the dashboard uses; override to fit the service. */
export type Copy = {
  /** What a connected agent is called, plural (default "Sessions"). */
  sessions: string
  /** What the read-only switch says it prevents. */
  readOnlyDescription: string
}

export type DashboardConfig = {
  /** The upstream product's name, e.g. "HackMD". */
  name: string
  /** URL of a square logo, e.g. "/hackmd.png". */
  logo?: string
  logoClassName?: string
  /** The name MCP clients list the server under (default: the server's slug). */
  serverName?: string
  /** The login page's content, under the logo and title. */
  login: ComponentType
  /** Short line under the login title; a component may call hooks. */
  loginDescription?: Slot
  /** Small print under the sign-in; a component may call hooks. */
  loginFooter?: Slot
  /** How the sidebar shows the user. */
  userDisplay?: (user: User) => {
    name: string
    secondary?: string | null
    avatarUrl?: string | null
  }
  /** The link's health from `/api/me`; when not ok, a banner says so. The
   * default reads the framework's link status (`LinkStore`); a service
   * whose `link_status` reports something else must pass its own. */
  linkHealth?: (me: Me<unknown>) => LinkHealth
  /** For a service that links several upstream accounts per user (e.g. one
   * per workspace), as `GET /api/links` lists them. When set, the overview
   * lists the links. */
  links?: {
    /** How a link is named, e.g. its workspace (default: its key). */
    label?: (link: KeyedLink) => ReactNode
    /** The links' health; replaces `linkHealth`, with a banner for each
     * entry that is not ok or has a title. */
    health?: (links: KeyedLink[], me: Me<unknown>) => LinkHealth[]
  }
  /** Extra sidebar links, after Overview, Sessions, Outbox and Activity. */
  nav?: NavItem[]
  /** Extra routes inside the signed-in layout. */
  routes?: RouteObject[]
  /** Extra routes outside it, e.g. sign-in callbacks. */
  publicRoutes?: RouteObject[]
  /** Cards at the top of the overview, e.g. the linked account. */
  overviewCards?: ComponentType[]
  /** Extra cards on a session's page, e.g. which workspaces it may touch. */
  sessionCards?: ComponentType<SessionCardProps<never>>[]
  /** Replaces the session page's tools card, e.g. with one that sets
   * actions per workspace (see `ToolPolicyEditor`); `false` hides it. */
  sessionToolsCard?: ComponentType<SessionCardProps<never>> | false
  /** Extra badges for a session, e.g. "Limited workspaces". */
  sessionBadges?: (session: AgentSession<never>) => ReactNode
  consent?: {
    /** Whether the read-only switch starts on for new connections. */
    readOnly?: boolean
    /** Whether the outbox switch starts on for new connections. */
    outbox?: boolean
    /** Shown above the consent form. */
    intro?: ComponentType<{ request: OAuthRequest }>
  }
  /** Special rendering of tool calls, by tool name. */
  toolCalls?: Record<string, ToolCallRenderer>
  /** Tool groups' display names, by `ToolInfo.group`. */
  toolGroups?: Record<string, string>
  copy?: Partial<Copy>
}

export type ResolvedConfig = DashboardConfig & { copy: Copy }

const DEFAULT_COPY = (config: DashboardConfig): Copy => ({
  sessions: "Sessions",
  readOnlyDescription: `Block every tool that changes something in ${config.name}.`,
})

export function resolveConfig(config: DashboardConfig): ResolvedConfig {
  return { ...config, copy: { ...DEFAULT_COPY(config), ...config.copy } }
}

const ConfigContext = createContext<ResolvedConfig | null>(null)

export function ConfigProvider({
  config,
  children,
}: {
  config: ResolvedConfig
  children: ReactNode
}) {
  return <ConfigContext value={config}>{children}</ConfigContext>
}

/** The dashboard's configuration. */
export function useDashboardConfig(): ResolvedConfig {
  const config = useContext(ConfigContext)
  if (!config) {
    throw new Error("useDashboardConfig must be used inside the dashboard")
  }
  return config
}
