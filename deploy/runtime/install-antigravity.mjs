import { createHash } from "node:crypto"
import { createWriteStream } from "node:fs"
import { pipeline } from "node:stream/promises"
import { execFileSync } from "node:child_process"
import { rmSync } from "node:fs"

const versions = {
  arm64: ["arm", "1d9356f01104f43ad851009ad0afd28edf909fe8e3d217469714841a44e38f788617468fa46990b95a53d3e56b7fe3602b76dc8781364215ddd6d498cd1527b9"],
  x64: ["x64", "b9ac5518d117a83a2e785a9d8e82f923a3b90fc2babf412fce90d374d82627a1b40e3b54896420e70b2cb2ecbdd92ba83f14b1400ca543d377da1ade3437bb9b"],
}
const [platform, checksum] = versions[process.arch]
const url = `https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.31-6688508300099584/linux-${platform}/cli_linux_${process.arch}.tar.gz`
const response = await fetch(url)
if (!response.ok) throw new Error(`Antigravity download failed (${response.status})`)
const hash = createHash("sha512")
const archive = "/tmp/antigravity.tar.gz"
try {
  await pipeline(response.body, async function* (chunks) {
    for await (const chunk of chunks) {
      hash.update(chunk)
      yield chunk
    }
  }, createWriteStream(archive, { flags: "wx" }))
  if (hash.digest("hex") !== checksum) throw new Error("Antigravity checksum mismatch")
  execFileSync("tar", ["-xzf", archive, "antigravity"])
  execFileSync("install", ["-m", "0755", "antigravity", "node_modules/.bin/agy"])
  rmSync("antigravity")
} finally {
  rmSync(archive, { force: true })
}
