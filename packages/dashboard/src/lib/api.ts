// Types mirror the mcp-backbone dashboard API (`/api/*`).

/** A JSON object of the service's making. */
export type JsonObject = Record<string, unknown>

/** The signed-in dashboard user. */
export type User = {
  id: string
  /** The identity's stable ID at its provider. */
  subject: string
  /** The handle the allowlist matches, e.g. a username. */
  login: string | null
  name: string | null
  email: string | null
  avatar_url: string | null
  /** Whatever else the service keeps about the user. */
  profile: JsonObject
}

export type LinkState = "ok" | "renewing" | "needs_relink"

/** The default shape of `Me["link"]`: the stored link, or null. */
export type LinkStatus = {
  status: LinkState
  expires_at: string | null
  last_ok_at: string | null
  last_error: string | null
  metadata: JsonObject
  created_at: string
  updated_at: string
} | null

/** `GET /api/me`. `L` is the service's link status. */
export type Me<L = LinkStatus> = { user: User; link: L }

/** `GET /api/meta`: what the server says about itself. */
export type Meta = {
  backbone_version: string
  service: { slug: string; name: string; version: string; icon: string | null }
  features: { outbox: boolean; push: boolean }
  mcp_url: string
}

/** A connected agent. `S` is the service's scope. */
export type AgentSession<S = unknown> = {
  id: string
  name: string
  client_id: string
  client_name: string | null
  origin: string | null // e.g. "claude.ai", "chatgpt.com", "localhost"
  enabled: boolean
  read_only: boolean
  allowed_tools: string[] | null // null = all tools
  scope: S
  use_outbox: boolean
  outbox_ttl_minutes: number
  /** Calls of this session waiting in the outbox. */
  outbox_count: number
  /** Every call this session made. */
  call_count: number
  created_at: string
  last_used_at: string | null
}

export type ToolKind = "read" | "write"

export type ToolInfo = {
  name: string
  title: string
  description: string
  kind: ToolKind
  /** A write that removes or replaces something the user cannot get back. */
  destructive: boolean
  /** For grouping, e.g. the API area it belongs to. */
  group?: string
  /** The tool's JSON Schema for its arguments. */
  input_schema: JsonObject
  /** The service's hints for the outbox editor. */
  ui?: ToolUiHints
}

/** Hints a service gives the outbox editor about a tool's arguments. */
export type ToolUiHints = {
  /** Arguments the user may not change before approving. */
  readonly?: string[]
  /** Arguments that hold long text, edited in a text area. */
  multiline?: string[]
  /** Arguments that are hidden in the editor. */
  hidden?: string[]
  [key: string]: unknown
}

export type ToolCallStatus =
  "running" | "ok" | "error" | "denied" | "queued" | "discarded" | "expired"

export type ToolCall = {
  id: string
  session_id: string
  session_name: string
  tool: string
  /** As logged: long strings are truncated. */
  arguments: JsonObject
  /** The agent's arguments, when the user edited them before approving. */
  original_arguments: JsonObject | null
  status: ToolCallStatus
  result: unknown | null
  error: string | null
  duration_ms: number | null
  created_at: string
  outbox_expires_at: string | null
  decided_at: string | null
}

/** `GET /api/tool-calls/:id`. */
export type ToolCallDetail = ToolCall & {
  /** The full arguments while the call waits in the outbox, else null. */
  editable_arguments: JsonObject | null
}

export type OAuthRequest = {
  client_id: string
  client_name: string | null
  client_uri: string | null
  logo_uri: string | null
  origin: string | null
  redirect_uri: string
  scope: string
  /** Set when re-authorizing a client that already has an active session. */
  existing_session: {
    name: string
    read_only: boolean
    use_outbox: boolean
  } | null
}

export type ToolCallPage = { items: ToolCall[]; next_before: string | null }

export class ApiError extends Error {
  readonly status: number
  readonly code: string

  constructor(status: number, code: string, message: string) {
    super(message)
    this.name = "ApiError"
    this.status = status
    this.code = code
  }
}

export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401
}

type Method = "GET" | "POST" | "PATCH" | "DELETE"

async function request<T>(
  method: Method,
  path: string,
  body?: unknown
): Promise<T> {
  const response = await fetch(path, {
    method,
    credentials: "same-origin",
    // The server rejects non-JSON mutations as a CSRF defence.
    headers:
      method === "GET" ? undefined : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  })

  if (!response.ok) {
    throw await toApiError(response)
  }
  if (response.status === 204) {
    return undefined as T
  }
  return (await response.json()) as T
}

async function toApiError(response: Response): Promise<ApiError> {
  try {
    const { error, message } = (await response.json()) as {
      error?: string
      message?: string
    }
    return new ApiError(
      response.status,
      error ?? "unknown",
      message ?? response.statusText
    )
  } catch {
    return new ApiError(
      response.status,
      "unknown",
      response.statusText || "Request failed"
    )
  }
}

/** Builds `path?query`, skipping empty values. */
export function withQuery(
  path: string,
  params: Record<string, string | number | null | undefined>
): string {
  const search = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== "") {
      search.set(key, String(value))
    }
  }
  const query = search.toString()
  return query ? `${path}?${query}` : path
}

export const api = {
  get: <T>(path: string) => request<T>("GET", path),
  post: <T>(path: string, body: unknown = {}) => request<T>("POST", path, body),
  patch: <T>(path: string, body: unknown) => request<T>("PATCH", path, body),
  delete: (path: string, body?: unknown) => request<void>("DELETE", path, body),
}
