# @nat1an/mcp-backbone-dashboard

The dashboard of an [mcp-backbone](https://github.com/Nat1anWasTaken/mcp-backbone)
server, where users sign in, approve and manage the AI agents connected to
their account, review the outbox, and read the activity log. Use the same
version as the server's `mcp-backbone` crate.

React 19, React Router 8, TanStack Query 5, Tailwind CSS 4 and shadcn
components on Base UI.

## Setup

```ts
// vite.config.ts
import { backbone } from "@nat1an/mcp-backbone-dashboard/vite"
import { defineConfig } from "vite"

export default defineConfig({ plugins: [backbone()] })
```

`backbone()` adds React and Tailwind, proxies the server's paths in
development (`BACKEND_URL`, default http://localhost:8080; more with
`proxy`), splits vendor chunks, and serves the Web Push service worker at
`/sw.js`.

```css
/* src/index.css */
@import "tailwindcss";
@import "@nat1an/mcp-backbone-dashboard/styles.css";

/* Optional: the brand. */
:root {
  --primary: oklch(0.62 0.19 150);
}
```

```tsx
// src/main.tsx
import { mountDashboard } from "@nat1an/mcp-backbone-dashboard"

import "./index.css"
import { Login } from "./login"
import { AccountCard } from "./account-card"

mountDashboard({
  name: "Notes",
  logo: "/notes.png",
  login: Login,
  loginDescription: "Sign in to choose which AI agents can use your notes.",
  overviewCards: [AccountCard],
})
```

## Configuration

| Option                                                |                                                                                                                                                                                                                          |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `name`, `logo`, `logoClassName`                       | The upstream product, e.g. "HackMD"; the dashboard calls itself "HackMD MCP".                                                                                                                                            |
| `login`                                               | The login page's content. Post to the service's sign-in route and navigate to `nextPath(search)` (it may be a server route such as `/oauth/authorize`).                                                                  |
| `loginDescription`, `loginFooter`                     | The line under the login title and the small print under the sign-in: a node, or a component (which may call hooks).                                                                                                     |
| `serverName`                                          | The name in `claude mcp add …` commands; default the server's slug.                                                                                                                                                      |
| `userDisplay(user)`                                   | How the sidebar shows the user.                                                                                                                                                                                          |
| `linkHealth(me)`                                      | Whether the linked account works; when not, a banner and the consent screen say so. The default reads the framework's link status (`LinkStore`); a service whose `link_status` reports something else must pass its own. |
| `links.label(link)`, `links.health(links, me)`        | For a service that links several accounts per user (`GET /api/links`): the overview lists them by `label` (default: the key), and `health` gives a banner per entry in place of `linkHealth`.                            |
| `nav`, `routes`, `publicRoutes`                       | Extra sidebar links and pages, inside or outside the signed-in layout. A link's `icon` is any `ComponentType<{ className?: string }>`, e.g. a `lucide-react` icon of the app's own version.                              |
| `overviewCards`                                       | Cards at the top of the overview, e.g. the linked account.                                                                                                                                                               |
| `sessionCards`, `sessionBadges`                       | A session's extra settings, e.g. its scope editor, and badges.                                                                                                                                                           |
| `sessionToolsCard`                                    | Replaces the session's tools card, e.g. with actions per workspace built from `ToolPolicyEditor`; `false` hides it.                                                                                                      |
| `consent.readOnly`, `consent.outbox`, `consent.intro` | Defaults and extra content of the consent screen.                                                                                                                                                                        |
| `toolCalls[tool]`                                     | `arguments`, `result`, `aside` (with `hasAside(call, args)` to leave it out for some calls), and per-argument `fields` editors, for tools that read better than JSON.                                                    |
| `toolGroups`                                          | Display names of `ToolInfo.group`s.                                                                                                                                                                                      |
| `copy`                                                | Words, e.g. `sessions: "Connected clients"`.                                                                                                                                                                             |

The outbox editor picks a field for each argument from the tool's input
schema, following local `$ref`s (schemars puts enums in `$defs`), so enum
arguments get a select.

Pages and hooks for the service's own UI are exported too (`useMe`,
`useSessions`, `useUpdateSession`, `useSessionTools`, `useLinks`,
`LoginShell`, `PageHeader`, `ErrorAlert`, `ToolPolicyEditor`,
`ToolActionSelect`, …), and the UI components under `@nat1an/mcp-backbone-dashboard/ui/*`.
`LoginShell` takes `description` and `footer` like the config's, and a
`className` for its card, e.g. `max-w-md` for a wider sign-in step.

## License

MIT
