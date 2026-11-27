import type { LinkHealth, ResolvedConfig } from "../config"
import type { LinkStatus, Me } from "./api"

/** The link's health as the default `/api/me` link status tells it. */
export function defaultLinkHealth(name: string, me: Me<unknown>): LinkHealth {
  const link = me.link as LinkStatus | undefined
  if (!link) {
    return {
      ok: false,
      title: `No ${name} account is linked`,
      description: `Agents can't do anything until you link your ${name} account.`,
    }
  }
  if (link.status === "needs_relink") {
    return {
      ok: false,
      title: `${name} no longer accepts your sign-in`,
      description:
        link.last_error ?? `Sign in again to keep your agents working.`,
    }
  }
  return { ok: true }
}

export function linkHealth(
  config: ResolvedConfig,
  me: Me<unknown>
): LinkHealth {
  return config.linkHealth
    ? config.linkHealth(me)
    : defaultLinkHealth(config.name, me)
}
