// A Vite preset for apps that render the mcp-backbone dashboard.

import { readFileSync } from "node:fs"
import { fileURLToPath } from "node:url"

import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import type { Plugin, PluginOption } from "vite"

export type BackboneOptions = {
  /** Where the server runs in development (default `BACKEND_URL` or
   * http://localhost:8080). */
  backend?: string
  /** More paths the dev server sends to the backend, besides the
   * framework's `/api`, `/auth`, `/oauth`, `/.well-known` and `/mcp`. */
  proxy?: string[]
  /** Serve and emit the Web Push service worker at `/sw.js` (default true). */
  serviceWorker?: boolean
}

const PROXIED = ["/api", "/auth", "/oauth", "/.well-known", "/mcp"]

/** React, Tailwind, the dev proxy, vendor chunks and `/sw.js`. */
export function backbone(options: BackboneOptions = {}): PluginOption[] {
  const backend =
    options.backend ?? process.env.BACKEND_URL ?? "http://localhost:8080"
  const paths = [...PROXIED, ...(options.proxy ?? [])]
  const config: Plugin = {
    name: "mcp-backbone:config",
    config: () => ({
      server: {
        proxy: Object.fromEntries(paths.map((path) => [path, backend])),
      },
      build: {
        rolldownOptions: {
          output: {
            codeSplitting: {
              groups: [
                {
                  name: "react",
                  test: /node_modules[\\/](react|react-dom|react-router|scheduler)[\\/]/,
                },
                { name: "vendor", test: /node_modules/ },
              ],
            },
          },
        },
      },
    }),
  }
  const plugins: PluginOption[] = [react(), tailwindcss(), config]
  if (options.serviceWorker !== false) {
    plugins.push(serviceWorker())
  }
  return plugins
}

/** The package's service worker, served and emitted at `/sw.js`. */
function serviceWorker(): Plugin {
  const source = () =>
    readFileSync(fileURLToPath(new URL("../sw.js", import.meta.url)), "utf8")
  return {
    name: "mcp-backbone:service-worker",
    configureServer(server) {
      server.middlewares.use("/sw.js", (_request, response) => {
        response.setHeader("Content-Type", "text/javascript")
        response.end(source())
      })
    },
    generateBundle() {
      this.emitFile({ type: "asset", fileName: "sw.js", source: source() })
    },
  }
}
