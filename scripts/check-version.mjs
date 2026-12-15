import fs from 'node:fs'

const root = new URL('..', import.meta.url)
const cargo = fs.readFileSync(new URL('Cargo.toml', root), 'utf8')
const pkg = JSON.parse(fs.readFileSync(new URL('package.json', root), 'utf8'))
const workspace = cargo.match(/\[workspace\.package\][\s\S]*?version\s*=\s*"([^"]+)"/)?.[1]
const tag = process.env.GITHUB_REF_NAME?.replace(/^v/, '')

if (!workspace || workspace !== pkg.version) {
  throw new Error(`version mismatch: Cargo.toml=${workspace} package.json=${pkg.version}`)
}
if (tag && tag !== workspace) {
  throw new Error(`tag mismatch: tag=${tag} workspace=${workspace}`)
}
console.log(`version OK: ${workspace}${tag ? ` (tag ${tag})` : ''}`)
