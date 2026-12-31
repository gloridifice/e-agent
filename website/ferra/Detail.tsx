import { useState } from 'react'
import { ArrowRight, ChevronDown } from 'lucide-react'
import train from '../../crates/e-desktop/assets/gallery/train.jpg'
import beacon from '../../crates/e-desktop/assets/gallery/beacon.webp'
import cabin from '../../crates/e-desktop/assets/gallery/cabin.webp'
import { Character } from '../replica/src/bot/avatars/Character'
import { colors } from '../replica/src/bot/colors'
import { groups } from '../replica/src/Activity'
import { sampleLanguage, type Language } from '../locale'
import { fixtures, type Fixture } from '../replica/src/simulation'
import type { Translate } from '../src/language'

export const featureNames = {
  speed: 'Native Speed',
  memory: 'Low Memory',
  bot: 'Workspace Bot',
  gallery: 'Image Preview',
  audit: 'Audit Trail',
  focus: 'Quiet Focus',
}
export const features = Object.keys(featureNames) as (keyof typeof featureNames)[]
const samples = {
  bot: { session: 'workspace-bot', text: 'botNote', link: 'tryBot' },
  gallery: { session: 'demo-gallery', text: 'galleryNote', link: 'openGallery' },
  audit: { session: 'search', text: 'auditNote', link: 'viewDiff' },
  focus: { session: 'demo-tools', text: 'focusNote', link: 'viewActivity' },
} as const

function Measurement({ speed, t }: { speed: boolean; t: Translate }) {
  return (
    <div className="spread measurement">
      <h2>{t(speed ? 'scrollTime' : 'idle')}</h2>
      <div className="reading">
        {speed ? '8.648' : '80.203'} <i>{speed ? 'ms' : 'MiB'}</i>
      </div>
      <p>{t(speed ? 'scrollNote' : 'memoryNote')}</p>
      <small>
        {t('recorded')} · Windows Release · 2400 × 1600 px / 200%
      </small>
    </div>
  )
}

function Audit({ fixture }: { fixture: Fixture }) {
  const edit = fixture.items?.find((item) => 'Tool' in item && item.Tool.detail.startsWith('diff --git'))
  if (!edit || !('Tool' in edit)) return null
  const lines = edit.Tool.detail.split('\n')
  const start = lines.findIndex((line) => /^-[^-]/.test(line))
  return (
    <div className="edit-sample">
      <code>{lines[2].replace('+++ b/', '')}</code>
      <pre>
        {lines.slice(start, start + 5).map((line, i) => (
          <span key={i} className={line.startsWith('-') ? 'removed' : 'added'}>
            {line}
          </span>
        ))}
      </pre>
    </div>
  )
}

function Focus({ fixture, t }: { fixture: Fixture; t: Translate }) {
  const [expanded, setExpanded] = useState(false)
  const activity = groups(fixture.items ?? []).find((group) => 'rows' in group && group.closed)
  if (!activity || !('rows' in activity)) return null
  const { rows } = activity
  const count = rows.length - 6
  return (
    <div className="focus-sample">
      {rows.map((row, i) => (
        <div key={i}>
          {i === 3 && count > 0 && (
            <button aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
              <ChevronDown />
              {expanded ? t('collapse') : t('showRows').replace('{n}', String(count))}
            </button>
          )}
          {(expanded || i < 3 || i >= rows.length - 3) && (
            <code>{row.map(({ value }) => (value.thinking ? t('thinking') : value.label)).join(' · ')}</code>
          )}
        </div>
      ))}
    </div>
  )
}

interface Props {
  name: (typeof features)[number]
  t: Translate
  language: Language
  onDemo: (session: string, image?: string) => void
}

export function Detail({ name, t, language, onDemo }: Props) {
  if (name === 'speed' || name === 'memory') return <Measurement speed={name === 'speed'} t={t} />
  const { session, text, link } = samples[name]
  const fixture = fixtures[sampleLanguage(language)].find((row) => row.id === session)
  return (
    <div className="spread">
      {name === 'bot' && <div className="bot-sample"><Character shape="花火原版" color={colors.玫瑰} pose="work" live /></div>}
      {name === 'gallery' && (
        <div className="gallery-sample">
          {[
            [train, t('train')],
            [beacon, t('beacon')],
            [cabin, t('cabin')],
          ].map(([src, alt]) => (
            <button key={src} onClick={() => onDemo(session, src)}>
              <img src={src} alt={alt} />
            </button>
          ))}
        </div>
      )}
      {name === 'audit' && fixture && <Audit fixture={fixture} />}
      {name === 'focus' && fixture && <Focus fixture={fixture} t={t} />}
      <p>{t(text)}</p>
      <button className="enter" onClick={() => onDemo(session)}>
        {t(link)} <ArrowRight />
      </button>
    </div>
  )
}
