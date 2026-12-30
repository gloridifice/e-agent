import { createContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { ArrowUpRight, Check, Copy, Download, Monitor, Terminal, X } from 'lucide-react'
import { detectedPlatform, discover, installers, offlineRelease, platforms, repository, type Edition, type Release } from './releases'
import type { Translate } from './language'
import './downloads.css'

export const OpenDownloads = createContext<() => void>(() => {})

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
    <div className="methods">
      {options.map(([label], i) => <button key={label} aria-pressed={i === index}
        onClick={() => { select(i); set(undefined) }}>{label}</button>)}
      <button className="copy-command" onClick={async () => {
        try { await navigator.clipboard.writeText(command); set('copied') }
        catch { set('copyError') }
      }}>{feedback === 'copied' ? <Check /> : <Copy />}<span aria-live="polite">{feedback ? t(feedback) : t('copy')}</span></button>
    </div>
    <code>{command}</code>
  </div>
}

function Packages({ releases, fallback, retry, t }: {
  releases: Release[]; fallback: boolean; retry: () => void; t: Translate
}) {
  const [platform, setPlatform] = useState(detectedPlatform)
  const [edition, setEdition] = useState<Edition>('desktop')
  const [tag, setTag] = useState(releases[0].tag)
  const [choice, choose] = useState('')
  const release = releases.find(r => r.tag === tag)!
  const files = release.packages.filter(file => file.edition === edition && file.platform === platform)
  const selected = files.find(file => file.name === choice) ?? files[0]
  const latest = !fallback && release === releases[0] && tag.startsWith('v')
  const direct = platform === 'Windows' ? 'PowerShell' : 'curl'
  const download = selected && (platform === 'Windows'
    ? `Invoke-WebRequest -Uri '${selected.url}' -OutFile '${selected.name}'`
    : `curl -fLO '${selected.url}'${selected.format === 'AppImage' ? ` && chmod +x '${selected.name}'` : ''}`)
  return <>
    <div className="download-options">
      <div className="editions">
        <button aria-pressed={edition === 'desktop'} onClick={() => setEdition('desktop')}><Monitor />{t('desktop')}</button>
        <button aria-pressed={edition === 'terminal'} onClick={() => setEdition('terminal')}><Terminal />{t('terminal')}</button>
      </div>
      <select aria-label={t('version')} value={tag} onChange={event => setTag(event.target.value)}>
        {['Stable', 'Preview'].map(channel => {
          const group = releases.filter(r => r.tag.startsWith(channel === 'Stable' ? 'v' : 'preview-'))
          return group.length > 0 && <optgroup label={channel} key={channel}>
            {group.map(r => <option key={r.tag} value={r.tag}>{r.tag}</option>)}
          </optgroup>
        })}
      </select>
    </div>
    {fallback && <p role="status">{t('offline')} <button onClick={retry}>{t('retry')}</button></p>}
    <p>{t(edition === 'desktop' ? 'includes' : 'terminalNote')}</p>
    <div className="platforms">
      {platforms.map(name => <button key={name} aria-pressed={platform === name} onClick={() => setPlatform(name)}>{name}</button>)}
      <small>{platform === 'macOS' ? 'Apple Silicon' : 'x64'}</small>
    </div>
    <div className="packages">
      {files.map((file, index) => {
        const label = file.format === 'setup' || file.format === 'portable' ? t(file.format) : file.format
        return <div key={file.name}>
          <button aria-pressed={selected === file} onClick={() => choose(file.name)} title={t('selectPackage')}>
            <i />{label}{index === 0 && files.length > 1 && <small>{t('recommended')}</small>}
          </button>
          {!!file.size && <small>{(file.size / 1048576).toFixed(1)} MB</small>}
          <a href={file.url} title={file.name} aria-label={`${t('install')} ${label}`} onClick={() => choose(file.name)}><Download />{t('install')}</a>
        </div>
      })}
      {!selected && <p role="status">{t('unavailable')}</p>}
    </div>
    {selected && <Commands key={selected.name} t={t} options={[
      ...(latest && selected.format !== 'portable' ? installers(platform, edition) : []), [direct, download],
    ]} />}
    <footer>
      <a href={`${repository}/releases/tag/${tag}`} target="_blank" rel="noreferrer">{t('notes')} <ArrowUpRight /></a>
      {release.checksum && <a href={release.checksum}>SHA256 <Download /></a>}
    </footer>
  </>
}

export function Downloads({ t, children }: { t: Translate; children: ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [releases, set] = useState<Release[]>()
  const loading = useRef(false)
  async function refresh() {
    if (loading.current) return
    loading.current = true
    set(undefined)
    try { set(await discover(AbortSignal.timeout(8000))) }
    catch { set([offlineRelease]) }
    finally { loading.current = false }
  }
  return <OpenDownloads.Provider value={() => {
    dialog.current?.showModal()
    if (!releases || releases[0] === offlineRelease) void refresh()
  }}>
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
