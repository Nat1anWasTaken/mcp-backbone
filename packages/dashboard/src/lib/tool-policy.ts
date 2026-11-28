import type {
  AgentSession,
  ToolAction,
  ToolClass,
  ToolInfo,
  ToolPolicy,
} from "./api"

/** What the tool does, as permissions tell tools apart. */
export function toolClass(
  tool: Pick<ToolInfo, "kind" | "destructive">
): ToolClass {
  if (tool.kind === "read") {
    return "read"
  }
  return tool.destructive ? "destructive" : "write"
}

/** The policy's action for `tool`, and whether the policy names it. */
export function policyAction(
  policy: ToolPolicy,
  tool: Pick<ToolInfo, "name" | "kind" | "destructive">
): { action: ToolAction; named: boolean } {
  const named = policy.tools[tool.name]
  return named
    ? { action: named, named: true }
    : { action: policy.defaults[toolClass(tool)], named: false }
}

/** Whether any of the policy's actions sends calls to the outbox. */
export function usesOutbox(policy: ToolPolicy): boolean {
  return [
    ...Object.values(policy.defaults),
    ...Object.values(policy.tools),
  ].includes("outbox")
}

/**
 * The policy that does what a session's `allowed_tools` and `use_outbox`
 * do with `tools`: tools it does not allow are denied, and with the outbox
 * (when the server has one) writes wait there.
 */
export function policyFromLegacy(
  session: Pick<AgentSession<unknown>, "allowed_tools" | "use_outbox">,
  tools: Pick<ToolInfo, "name">[],
  outbox: boolean
): ToolPolicy {
  const write: ToolAction = outbox && session.use_outbox ? "outbox" : "allow"
  const allowed = session.allowed_tools
  const denied =
    allowed === null ? [] : tools.filter((tool) => !allowed.includes(tool.name))
  return {
    defaults: { read: "allow", write, destructive: write },
    tools: Object.fromEntries(denied.map((tool) => [tool.name, "deny"])),
  }
}
