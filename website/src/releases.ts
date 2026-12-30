export const repository = 'https://github.com/gloridifice/e-agent'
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
  draft: boolean
  prerelease: boolean
  assets: { name: string; size: number }[]
}

// Generate only known installer names, never shell commands from arbitrary asset strings.
function packages(tag: string, assets?: Published['assets']) {
  const label = tag.replace(/^v/, '')
  const url = `${repository}/releases/download/${tag}/`
  const files = new Map(assets?.map(file => [file.name, file.size]))
  const packages = formats.flatMap(([platform, edition, format, suffix, legacy]) => {
    const prefix = edition === 'desktop' ? 'e-desktop' : 'TUIONLY_e-tui'
    let name = `${prefix}-${label}-${suffix}`
    if (assets && !files.has(name) && legacy) name = `e-${tag}-${legacy}`
    if (assets && !files.has(name)) return []
    return [{ platform, edition, format, name, url: url + name, size: files.get(name) }]
  })
  return { tag, packages, checksum: !assets || files.has('SHA256SUMS') ? url + 'SHA256SUMS' : undefined }
}
export type Release = ReturnType<typeof packages>
// Last verified complete release for browsers that cannot reach the GitHub API.
export const offlineRelease = packages('v0.5.2')

export async function discover(signal: AbortSignal) {
  const results: Release[] = []
  for (let page = 1; ; page++) {
    const response = await fetch(`https://api.github.com/repos/gloridifice/e-agent/releases?per_page=100&page=${page}`, { signal })
    if (!response.ok) throw Error(response.statusText)
    const releases: Published[] = await response.json()
    for (const { tag_name: tag, draft, prerelease, assets } of releases) {
      if (draft || !(prerelease ? /^preview-\d{8}\.\d+$/ : /^v\d+\.\d+\.\d+$/).test(tag)) continue
      const release = packages(tag, assets)
      if (release.packages.length) results.push(release)
    }
    if (!response.headers.get('Link')?.includes('rel="next"')) break
  }
  if (!results.length) throw Error('No packages')
  return results.sort((a, b) => b.tag.localeCompare(a.tag, 'en', { numeric: true }))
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
