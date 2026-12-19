import { useEffect, useRef, useState } from 'react'
import { ArrowDown, Maximize, Minimize, Pause, Play, Plus, X } from 'lucide-react'
import type { Language } from '../replica/src/i18n'
import type { Translate } from '../src/language'
import { GitHubLink, InstallLink } from '../src/links'
import { ocean } from './ocean'
import gulls from './assets/gulls.svg'
import ferris from './assets/ferris.svg'
import crest from './assets/crest.jpg'
import shore from './assets/shore.mp4'
import { Detail, features, featureNames } from './Detail'
import './tide.css'

function Waves({ active, t }: { active: boolean; t: Translate }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const movie = useRef<HTMLVideoElement>(null)
  const poster = useRef<HTMLImageElement>(null)
  const [motion, setMotion] = useState(() => !matchMedia('(prefers-reduced-motion: reduce)').matches)
  const [failed, setFailed] = useState(false)
  useEffect(() => ocean(canvas.current!, movie.current!, poster.current!), [])
  useEffect(() => {
    const media = matchMedia('(prefers-reduced-motion: reduce)')
    const change = () => setMotion(!media.matches)
    media.addEventListener('change', change)
    return () => media.removeEventListener('change', change)
  }, [])
  useEffect(() => {
    const video = movie.current!
    let live = true
    function update() {
      if (motion && active && !document.hidden && !failed) {
        video.play().catch((error) => {
          if (live && error.name !== 'AbortError') setMotion(false)
        })
      } else video.pause()
    }
    update()
    document.addEventListener('visibilitychange', update)
    return () => {
      live = false
      document.removeEventListener('visibilitychange', update)
      video.pause()
    }
  }, [motion, active, failed])
  const label = t(motion ? 'pause' : 'play')
  return (
    <>
      <div className="ocean" aria-hidden>
        <canvas ref={canvas} />
        <img ref={poster} src={crest} alt="" />
        <video ref={movie} muted playsInline loop src={shore} onError={() => setFailed(true)} />
      </div>
      {!failed && (
        <button className="wave-toggle" title={label} aria-label={label} onClick={() => setMotion(!motion)}>
          {motion ? <Pause /> : <Play />}
        </button>
      )}
    </>
  )
}

function Fullscreen({ t }: { t: Translate }) {
  const [full, setFull] = useState(!!document.fullscreenElement)
  useEffect(() => {
    const sync = () => setFull(!!document.fullscreenElement)
    document.addEventListener('fullscreenchange', sync)
    return () => document.removeEventListener('fullscreenchange', sync)
  }, [])
  if (!document.fullscreenEnabled) return null
  const label = t(full ? 'exitFullscreen' : 'fullscreen')
  return (
    <button
      className="screen-toggle"
      title={label}
      aria-label={label}
      onClick={() => {
        const task = full ? document.exitFullscreen() : document.documentElement.requestFullscreen()
        task.catch(() => setFull(!!document.fullscreenElement))
      }}
    >
      {full ? <Minimize /> : <Maximize />}
    </button>
  )
}

interface Props {
  t: Translate
  language: Language
  picker: React.ReactNode
  active: boolean
  showDetails: boolean
  onDetails: () => void
  onClose: () => void
  onDemo: (session?: string, image?: string) => void
}

export function Tide({ active, showDetails, onDetails, onClose, onDemo, t, language, picker }: Props) {
  const [selected, select] = useState(0)
  function browse(index: number) {
    select(index)
    onDetails()
  }
  return (
    <div className="ferra">
      <section className="scene tide" inert={!active} aria-label="e Desktop">
        <header>
          <div className="header-tools">
            <button className="index-toggle" aria-label={t('product')} onClick={onDetails}>
              <Plus />
            </button>
            {picker}
          </div>
          <span className="signature">Ferra</span>
          <div className="cover-links">
            <InstallLink t={t} />
            <GitHubLink />
          </div>
        </header>
        <h1 lang="en" aria-label="e Desktop">
          <em>e</em>
          <span>
            Desk<b>t</b>op
          </span>
        </h1>
        <p className="tagline">{t('tagline')}</p>
        <div className="wings">
          <button onClick={() => browse(0)}>
            <img src={gulls} alt="" />
            {t('native')}
            <br />
            {t('workspace')}
          </button>
          <button onClick={() => browse(1)}>
            <img src={ferris} alt="" />
            {t('built')}
            <br />
            Rust &amp; GPUI
          </button>
        </div>
        <Waves active={active} t={t} />
        <button className="scroll-cue" aria-label={t('try')} onClick={() => onDemo()}>
          <ArrowDown aria-hidden />
        </button>
        <Fullscreen t={t} />
      </section>
      <section className="scene feature-index" inert={!showDetails} aria-label={t('product')}>
        <header>
          <div className="header-tools">
            <button className="index-toggle" aria-label={t('close')} onClick={onClose}>
              <X />
            </button>
            {picker}
          </div>
          <span className="signature">e Desktop</span>
          <InstallLink t={t} />
        </header>
        <div className="chapters">
          <div className="contents" lang="en" translate="no">
            {features.map((name, i) => (
              <button
                key={name}
                aria-pressed={i === selected}
                onClick={() => select(i)}
                aria-controls="feature-detail"
              >
                {featureNames[name]}
                <sup>({i + 1})</sup>
              </button>
            ))}
          </div>
          <div id="feature-detail" aria-live="polite">
            <Detail key={selected} name={features[selected]} t={t} language={language} onDemo={onDemo} />
          </div>
        </div>
      </section>
    </div>
  )
}
