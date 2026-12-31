import { createContext, useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { ArrowUpRight, Check, Copy, Download, Monitor, Terminal, X } from 'lucide-react'
import { detectedPlatform, discover, downloadBase, fastest, installers, offlineRelease, platforms, repository, type Edition, type Platform, type Release, type Source } from './releases'
import type { Translate } from './language'
import './downloads.css'

export const OpenDownloads = createContext<() => void>(() => {})

function Choices({ className, children }: { className: string; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const group = ref.current!
    const active = group.querySelector<HTMLButtonElement>('button[aria-pressed=true]')!
    const align = () => {
      group.style.setProperty('--x', `${active.offsetLeft}px`)
      group.style.setProperty('--y', `${active.offsetTop}px`)
      group.style.setProperty('--w', `${active.offsetWidth}px`)
      group.style.setProperty('--h', `${active.offsetHeight}px`)
    }
    align()
    const observer = new ResizeObserver(align)
    observer.observe(group)
    for (const child of group.children) observer.observe(child)
    return () => observer.disconnect()
  }, [children])
  return <div ref={ref} className={`choices ${className}`}>{children}</div>
}

function Commands({ options, t }: { options: string[][]; t: Translate }) {
  const [index, select] = useState(0)
  const [feedback, set] = useState<'copied' | 'copyError'>()
  const command = options[index][1]
  useEffect(() => {
    if (!feedback) return
    const timer = setTimeout(() => set(undefined), 2000)
    return () => clearTimeout(timer)
  }, [feedback])
  return <div className="commands">
    <Choices className="methods">
      {options.map(([label], i) => <button key={label} aria-pressed={i === index}
        onClick={() => { select(i); set(undefined) }}>{label}</button>)}
      <button className="copy-command" onClick={async () => {
        try { await navigator.clipboard.writeText(command); set('copied') }
        catch { set('copyError') }
      }}>{feedback === 'copied' ? <Check /> : <Copy />}<span aria-live="polite">{feedback ? t(feedback) : t('copy')}</span></button>
    </Choices>
    <code>{command}</code>
  </div>
}

const platformMarks = {
  Windows: 'M2 2h9.3v9.3H2zm10.7 0H22v9.3h-9.3zM2 12.7h9.3V22H2zm10.7 0H22V22h-9.3z',
  macOS: 'M16.9 1c.1 2.7-2.1 5.3-4.8 5.3C12 3.8 14.2 1.2 16.9 1ZM20.8 8.6c-3.9 2.4-3.2 7.2.6 8.6-1 2.5-3 5.8-5.1 5.8-1.5 0-2.3-1-4.1-1s-2.8 1-4.1 1C5 23 1 15.4 3 10.3 4 7.8 6 6.5 8.2 6.5c1.7 0 3 1.1 4.1 1.1 1 0 2.7-1.2 4.5-1.2 1.7 0 3 .7 4 2.2Z',
  Linux: 'M12 1c-3.5 0-4.8 2.5-4.8 6.3 0 3.2-4.5 6.3-3.8 10.2L1.8 20q-.6 1.2 1 1.6l5.1 1.2q1.8.4 2.3-1.1h3.6q.5 1.5 2.3 1.1l5.1-1.2q1.6-.4 1-1.6l-1.6-2.5c.7-3.9-3.8-7-3.8-10.2C16.8 3.5 15.5 1 12 1Zm-2 4a1 1.5 0 1 0 .1 3A1 1.5 0 1 0 10 5Zm4 0a1 1.5 0 1 0 .1 3A1 1.5 0 1 0 14 5Zm-5 4 3-1.4L15 9l-3 1.7Zm.5 1.8 2.5 1.4 2.5-1.4q3 3.3 2.6 6.1L14 20h-4l-3.1-3.1q-.4-2.8 2.6-6.1Z',
}

function Packages({ releases, fallback, retry, t }: {
  releases: Release[]; fallback: boolean; retry: () => void; t: Translate
}) {
  const [platform, setPlatform] = useState(detectedPlatform)
  const [edition, setEdition] = useState<Edition>('desktop')
  const [tag, setTag] = useState(releases[0].tag)
  const release = releases.find(r => r.tag === tag)!
  const latest = !fallback && release === releases[0] && tag.startsWith('v')
  const [preference, setPreference] = useState<Source | 'auto'>('auto')
  const [probe, setProbe] = useState<{ tag: string; source: Source }>()
  const automatic = probe?.tag === tag ? probe.source : release.preferred
  const source = !release.mirrored ? 'GitHub' : preference === 'auto' ? automatic : preference
  const base = downloadBase(tag, source)
  useEffect(() => {
    if (!release.mirrored || release.preferred === 'Gitee' || preference !== 'auto') return
    const controller = new AbortController()
    const timer = setTimeout(() => controller.abort(), 3000)
    fastest(tag, controller.signal).then(source => {
      if (!controller.signal.aborted) setProbe({ tag, source })
    }).catch(() => {}).finally(() => { clearTimeout(timer); controller.abort() })
    return () => { clearTimeout(timer); controller.abort() }
  }, [release, tag, preference])
  return <>
    <div className="download-options">
      <Choices className="editions">
        <button aria-pressed={edition === 'desktop'} onClick={() => setEdition('desktop')}><Monitor />{t('desktop')}</button>
        <button aria-pressed={edition === 'terminal'} onClick={() => setEdition('terminal')}><Terminal />{t('terminal')}</button>
      </Choices>
      <div className="download-selectors">
        {release.mirrored && <select aria-label={t('source')} value={preference}
          onChange={event => setPreference(event.target.value as Source | 'auto')}>
          <option value="auto">{t('autoSource')} · {automatic}</option>
          <option>GitHub</option>
          <option>Gitee</option>
        </select>}
        <select aria-label={t('version')} value={tag} onChange={event => setTag(event.target.value)}>
          {['Stable', 'Preview'].map(channel => {
            const group = releases.filter(r => r.tag.startsWith(channel === 'Stable' ? 'v' : 'preview-'))
            return group.length > 0 && <optgroup label={channel} key={channel}>
              {group.map(r => <option key={r.tag} value={r.tag}>{r.tag}</option>)}
            </optgroup>
          })}
        </select>
      </div>
    </div>
    {fallback && <p role="status">{t('offline')} <button onClick={retry}>{t('retry')}</button></p>}
    <p>{t(edition === 'desktop' ? 'includes' : 'terminalNote')}</p>
    <Choices className="platforms">
      {platforms.map(name => <button key={name} aria-pressed={platform === name} onClick={() => setPlatform(name)}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" fillRule="evenodd" d={platformMarks[name]} /></svg>
        {name}
      </button>)}
      <small>{platform === 'macOS' ? 'Apple Silicon' : 'x64'}</small>
    </Choices>
    <div className="platform-pages">
      {platforms.map((name, index) => <div key={name} inert={platform !== name}
        data-side={index < platforms.indexOf(platform) ? 'left' : 'right'}>
        <PlatformPage platform={name} release={release} base={base} edition={edition} latest={latest} t={t} />
      </div>)}
    </div>
    <footer>
      <a href={`${repository}/releases/tag/${tag}`} target="_blank" rel="noreferrer">{t('notes')} <ArrowUpRight /></a>
      {release.checksum && <a href={base + 'SHA256SUMS'}>SHA256 <Download /></a>}
    </footer>
  </>
}

function PlatformPage({ platform, release, base, edition, latest, t }: {
  platform: Platform; release: Release; base: string; edition: Edition; latest: boolean; t: Translate
}) {
  const [choice, choose] = useState('')
  const files = release.packages.filter(file => file.edition === edition && file.platform === platform)
  const selected = files.find(file => file.name === choice) ?? files[0]
  const direct = platform === 'Windows' ? 'PowerShell' : 'curl'
  const download = selected && (platform === 'Windows'
    ? `Invoke-WebRequest -Uri '${base + selected.name}' -OutFile '${selected.name}'`
    : `curl -fLO '${base + selected.name}'${selected.format === 'AppImage' ? ` && chmod +x '${selected.name}'` : ''}`)
  return <>
    <div className="packages">
      {files.map((file, index) => {
        const label = file.format === 'setup' || file.format === 'portable' ? t(file.format) : file.format
        return <div key={file.name}>
          <button aria-pressed={selected === file} onClick={() => choose(file.name)} title={t('selectPackage')}>
            <i />{label}{index === 0 && files.length > 1 && <small>{t('recommended')}</small>}
          </button>
          {!!file.size && <small>{(file.size / 1048576).toFixed(1)} MB</small>}
          <a href={base + file.name} title={file.name} aria-label={`${t('install')} ${label}`} onClick={() => choose(file.name)}><Download />{t('install')}</a>
        </div>
      })}
      {!selected && <p role="status">{t('unavailable')}</p>}
    </div>
    {selected && <Commands key={base + selected.name} t={t} options={[
      ...(latest && selected.format !== 'portable' ? installers(platform, edition) : []), [direct, download],
    ]} />}
  </>
}

export function Downloads({ t, children }: { t: Translate; children: ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [releases, set] = useState<Release[]>()
  const loading = useRef(false)
  const refresh = useCallback(async () => {
    if (loading.current) return
    loading.current = true
    set(undefined)
    try { set(await discover(AbortSignal.timeout(4000))) }
    catch { set([offlineRelease]) }
    finally { loading.current = false }
  }, [])
  useEffect(() => { void refresh() }, [refresh])

  return <OpenDownloads.Provider value={() => dialog.current?.showModal()}>
    {children}
    <dialog className="downloads" ref={dialog} aria-labelledby="download-title"
      onClick={event => { if (event.target === event.currentTarget) dialog.current?.close() }}>
      <div>
        <header>
          <h2 id="download-title">{t('install')} <em>e</em></h2>
          <button aria-label={t('closeDialog')} onClick={() => dialog.current?.close()}><X /></button>
        </header>
        {releases ? <Packages releases={releases} fallback={releases[0] === offlineRelease} retry={refresh} t={t} />
          : <p role="status">{t('loading')}</p>}
        <a className="all-releases" href={`${repository}/releases`} target="_blank" rel="noreferrer">{t('allReleases')} <ArrowUpRight /></a>
      </div>
    </dialog>
  </OpenDownloads.Provider>
}
