export const repository = 'https://github.com/gloridifice/e-agent'
const mirror = 'https://gitee.com/gloridifice/e-agent'
export type Source = 'GitHub' | 'Gitee'
export function releasesPage(source: Source) {
  return `${source === 'Gitee' ? mirror : repository}/releases`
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

type Listing = ReturnType<typeof packages>

// An opaque download response can be a fast HTTP error. Race readable, validated
// catalog entries instead, retaining good pages if a later request fails.
export async function discover(signal: AbortSignal, publish: (entries: Release[]) => void) {
  const listings = new Map<string, Partial<Record<Source, Listing>> & { first: Source }>()
  async function catalog(source: Source) {
    const github = source === 'GitHub'
    const api = github ? 'https://api.github.com/repos' : 'https://gitee.com/api/v5/repos'
    for (let page = 1; page <= 10; page++) {
      const response = await fetch(`${api}/gloridifice/e-agent/releases?per_page=100&page=${page}&direction=desc`, { signal })
      if (!response.ok) return
      const releases: Published[] = await response.json()
      if (!Array.isArray(releases) || !releases.length) return
      for (const entry of releases) {
        if (!entry || !Array.isArray(entry.assets) || !entry.assets.every(a => typeof a?.name === 'string')) continue
        const { tag_name: tag, draft, prerelease, assets } = entry
        if (draft || typeof prerelease !== 'boolean' || typeof tag !== 'string' ||
          !(prerelease ? /^preview-\d{8}\.\d+$/ : /^v\d+\.\d+\.\d+$/).test(tag)) continue
        const release = packages(tag, assets)
        if (!release.packages.length || (!github && !release.checksum)) continue
        const listing = listings.get(tag) ?? { first: source }
        listing[source] = release
        listings.set(tag, listing)
      }
      if (listings.size) {
        const entries = [...listings.values()].map(({ GitHub, Gitee, first }) => {
          const release = GitHub ?? Gitee!
          const mirrored = !!Gitee && release.packages.every(file => Gitee.packages.some(other => file.name === other.name))
          return { ...release, mirrored, preferred: mirrored ? first : 'GitHub' as const }
        })
        publish(entries.sort((a, b) => b.tag.localeCompare(a.tag, 'en', { numeric: true })))
      }
      const pages = Number(response.headers.get('total_page'))
      const more = github ? response.headers.get('Link')?.includes('rel="next"')
        : pages > 0 ? page < pages : releases.length === 100
      if (!more) return
    }
  }
  await Promise.allSettled([catalog('GitHub'), catalog('Gitee')])
  if (!listings.size) publish([offlineRelease])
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
