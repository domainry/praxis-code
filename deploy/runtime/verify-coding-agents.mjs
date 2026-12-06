import { constants, readFileSync } from "node:fs"
import { access } from "node:fs/promises"
import { join } from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL(".", import.meta.url))
const manifest = JSON.parse(readFileSync(join(root, "package.json"), "utf8"))
const lock = JSON.parse(readFileSync(join(root, "package-lock.json"), "utf8"))
const lockedDependencies = lock.packages?.[""]?.dependencies ?? {}

for (const [name, version] of Object.entries(manifest.dependencies ?? {})) {
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`${name} must use an exact version`)
  }
  if (lockedDependencies[name] !== version) {
    throw new Error(`${name} package-lock version does not match package.json`)
  }
  const entry = lock.packages?.[`node_modules/${name}`]
  if (entry?.version !== version || !/^sha512-/.test(entry?.integrity ?? "")) {
    throw new Error(`${name} must have a matching sha512 integrity in package-lock.json`)
  }
}

if (process.argv.includes("--installed")) {
  for (const [name, version] of Object.entries(manifest.dependencies)) {
    const installed = JSON.parse(
      readFileSync(join(root, "node_modules", name, "package.json"), "utf8"),
    )
    if (installed.version !== version) {
      throw new Error(`${name} installed version ${installed.version} does not match ${version}`)
    }
  }
  for (const binary of [
    "amp",
    "amp-acp",
    "claude",
    "claude-agent-acp",
    "codex",
    "codex-acp",
    "copilot",
    "pi",
    "pi-acp",
  ]) {
    await access(join(root, "node_modules", ".bin", binary), constants.X_OK)
  }
}

console.log("Coding Agent package lock verified")
