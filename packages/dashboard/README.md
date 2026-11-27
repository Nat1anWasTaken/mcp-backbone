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

| Option                                                |                                                                                                                                                         |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `name`, `logo`, `logoClassName`                       | The upstream product, e.g. "HackMD"; the dashboard calls itself "HackMD MCP".                                                                           |
| `login`                                               | The login page's content. Post to the service's sign-in route and navigate to `nextPath(search)` (it may be a server route such as `/oauth/authorize`). |
| `loginDescription`                                    | The line under the login title.                                                                                                                         |
| `serverName`                                          | The name in `claude mcp add …` commands; default the server's slug.                                                                                     |
| `userDisplay(user)`                                   | How the sidebar shows the user.                                                                                                                         |
| `linkHealth(me)`                                      | Whether the linked account works; when not, a banner and the consent screen say so. The default reads the framework's link status.                      |
| `nav`, `routes`, `publicRoutes`                       | Extra sidebar links and pages, inside or outside the signed-in layout.                                                                                  |
| `overviewCards`                                       | Cards at the top of the overview, e.g. the linked account.                                                                                              |
| `sessionCards`, `sessionBadges`                       | A session's extra settings, e.g. its scope editor, and badges.                                                                                          |
| `consent.readOnly`, `consent.outbox`, `consent.intro` | Defaults and extra content of the consent screen.                                                                                                       |
| `toolCalls[tool]`                                     | `arguments`, `result`, `aside`, and per-argument `fields` editors, for tools that read better than JSON.                                                |
| `toolGroups`                                          | Display names of `ToolInfo.group`s.                                                                                                                     |
| `copy`                                                | Words, e.g. `sessions: "Connected clients"`.                                                                                                            |

Pages and hooks for the service's own UI are exported too (`useMe`,
`useSessions`, `useUpdateSession`, `LoginShell`, `PageHeader`, `ErrorAlert`,
…), and the UI components under `@nat1an/mcp-backbone-dashboard/ui/*`.

## License

MIT
