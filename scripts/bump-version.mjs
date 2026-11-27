#!/usr/bin/env node
// Bumps the crate and the npm package to the same next version.
//
//   node scripts/bump-version.mjs <current|patch|minor|major> [prerelease-id]
//
// `current` releases the version as it is, e.g. the first release.
// With a prerelease id (e.g. `rc`), a prerelease of the next version, or
// the next one of the current prerelease. Prints the new version.

import { readFileSync, writeFileSync } from "node:fs"

const [bump, pre] = process.argv.slice(2)
if (!["current", "patch", "minor", "major"].includes(bump)) {
  console.error(
    "usage: bump-version.mjs <current|patch|minor|major> [prerelease-id]"
  )
  process.exit(2)
}

const CARGO = "Cargo.toml"
const PACKAGE = "packages/dashboard/package.json"
const VERSION_TS = "packages/dashboard/src/version.ts"

const cargo = readFileSync(CARGO, "utf8")
const current = cargo.match(/\[workspace\.package\][^[]*?\nversion = "([^"]+)"/s)?.[1]
if (!current) throw new Error("no [workspace.package] version in Cargo.toml")

const [, major, minor, patch, preId, preN] =
  current.match(/^(\d+)\.(\d+)\.(\d+)(?:-([a-z]+)\.(\d+))?$/) ??
  (() => {
    throw new Error(`unsupported version ${current}`)
  })()
let next = [Number(major), Number(minor), Number(patch)]
if (bump === "current") {
  next = current
} else if (pre && preId === pre) {
  // Another prerelease of the same version.
  next = `${next.join(".")}-${pre}.${Number(preN) + 1}`
} else {
  if (!preId || pre) {
    if (bump === "major") next = [next[0] + 1, 0, 0]
    if (bump === "minor") next = [next[0], next[1] + 1, 0]
    if (bump === "patch") next = [next[0], next[1], next[2] + 1]
  }
  // Releasing a prerelease without an id finalizes it.
  next = pre ? `${next.join(".")}-${pre}.0` : next.join(".")
}

writeFileSync(
  CARGO,
  cargo
    .replace(
      /(\[workspace\.package\][^[]*?\nversion = )"[^"]+"/s,
      `$1"${next}"`
    )
    .replace(
      /(mcp-backbone = \{ path = "crates\/mcp-backbone", version = )"[^"]+"/,
      `$1"${next}"`
    )
)
const pkg = JSON.parse(readFileSync(PACKAGE, "utf8"))
pkg.version = next
writeFileSync(PACKAGE, JSON.stringify(pkg, null, 2) + "\n")
writeFileSync(VERSION_TS, `export const VERSION = "${next}"\n`)
console.log(next)
