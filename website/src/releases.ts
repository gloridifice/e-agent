export const repository = 'https://github.com/gloridifice/e-agent'
const mirror = 'https://gitee.com/gloridifice/e-agent'
export type Source = 'GitHub' | 'Gitee'
export function downloadBase(tag: string, source: Source) {
  return `${source === 'Gitee' ? mirror : repository}/releases/download/${tag}/`
}
export const platforms = ['Windows', 'macOS', 'Linux'] as const
export type Platform = (typeof platforms)[number]
export type Edition = 'desktop' | 'terminal'

export function detectedPlatform(): Platform {
  if (/Mac|iPhone|iPad/.test(navigator.platform)) return 'macOS'
  if (/Linux/.test(navigator.platform)) return 'Linux'
  return 'Windows'
}

const formats = [
  ['Windows', 'desktop', 'setup', 'windows-x64-setup.exe'],
  ['Windows', 'desktop', 'portable', 'windows-x64-portable.zip'],
  ['macOS', 'desktop', 'DMG', 'macos-arm64.dmg'],
  ['Linux', 'desktop', 'AppImage', 'linux-x64.AppImage'],
  ['Linux', 'desktop', 'DEB', 'linux-x64.deb'],
  ['Linux', 'desktop', 'RPM', 'linux-x64.rpm'],
  ['Windows', 'terminal', 'ZIP', 'windows-x64.zip', 'x86_64-pc-windows-msvc.zip'],
  ['macOS', 'terminal', 'tar.gz', 'macos-arm64.tar.gz', 'aarch64-apple-darwin.tar.gz'],
  ['Linux', 'terminal', 'tar.gz', 'linux-x64.tar.gz', 'x86_64-unknown-linux-gnu.tar.gz'],
] as const

interface Published {
  tag_name: string
  draft?: boolean
  prerelease: boolean
  assets: { name: string; size?: number }[]
}

// Generate only known installer names, never shell commands from arbitrary asset strings.
function packages(tag: string, assets?: Published['assets']) {
  const label = tag.replace(/^v/, '')
  const files = new Map(assets?.map(file => [file.name, file.size]))
  const packages = formats.flatMap(([platform, edition, format, suffix, legacy]) => {
    const prefix = edition === 'desktop' ? 'e-desktop' : 'TUIONLY_e-tui'
    let name = `${prefix}-${label}-${suffix}`
    if (assets && !files.has(name) && legacy) name = `e-${tag}-${legacy}`
    if (assets && !files.has(name)) return []
    return [{ platform, edition, format, name, size: files.get(name) }]
  })
  return { tag, packages, checksum: !assets || files.has('SHA256SUMS') }
}
export type Release = ReturnType<typeof packages> & { mirrored: boolean; preferred: Source }
// Bundled snapshot, verified anonymously on both hosts.
export const offlineRelease: Release = { ...packages('v0.5.3'), mirrored: true, preferred: 'GitHub' }

async function catalog(source: Source, signal: AbortSignal) {
  const github = source === 'GitHub'
  const api = github ? 'https://api.github.com/repos' : 'https://gitee.com/api/v5/repos'
  const results = new Map<string, ReturnType<typeof packages>>()
  for (let page = 1; ; page++) {
    const response = await fetch(`${api}/gloridifice/e-agent/releases?per_page=100&page=${page}`, { signal })
    if (!response.ok) throw Error(response.statusText)
    const releases: Published[] = await response.json()
    for (const { tag_name: tag, draft, prerelease, assets } of releases) {
      if (draft || !(prerelease ? /^preview-\d{8}\.\d+$/ : /^v\d+\.\d+\.\d+$/).test(tag)) continue
      const release = packages(tag, assets)
      if (release.packages.length && (github || release.checksum)) results.set(tag, release)
    }
    if (!response.headers.get('Link')?.includes('rel="next"')) break
  }
  return results
}

export async function discover(signal: AbortSignal): Promise<Release[]> {
  const [primary, secondary] = await Promise.all((['GitHub', 'Gitee'] as const).map(source =>
    catalog(source, signal).catch(() => new Map<string, ReturnType<typeof packages>>())
  ))
  const tags = new Set([...primary.keys(), ...secondary.keys()])
  if (!tags.size) throw Error('No packages')
  return [...tags].sort((a, b) => b.localeCompare(a, 'en', { numeric: true })).map(tag => {
    const release = primary.get(tag) ?? secondary.get(tag)!
    const copy = secondary.get(tag)
    const mirrored = !!copy && release.packages.every(file => copy.packages.some(other => file.name === other.name))
    return { ...release, mirrored, preferred: primary.has(tag) ? 'GitHub' : 'Gitee' }
  })
}

// Release redirects are opaque to browsers. The catalog establishes availability;
// the checksum request only measures latency and never authorizes a package.
export async function fastest(tag: string, signal: AbortSignal) {
  return Promise.any((['GitHub', 'Gitee'] as const).map(async source => {
    await fetch(downloadBase(tag, source) + 'SHA256SUMS', {
      mode: 'no-cors', credentials: 'omit', referrerPolicy: 'no-referrer', cache: 'no-store', signal,
    })
    return source
  }))
}

export function installers(platform: Platform, edition: Edition) {
  if (edition === 'desktop') {
    if (platform === 'Windows') return [['WinGet', 'winget install --id Gloridifice.EAgent -e']]
    if (platform === 'macOS') return [['Homebrew', 'brew install --cask gloridifice/tap/e-agent']]
    return []
  }
  return [platform === 'Windows'
    ? ['Scoop', 'scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket\nscoop install gloridifice/e-agent-tui']
    : ['Homebrew', 'brew install gloridifice/tap/e-agent-tui'],
    ['mise', "mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]'"]]
}
