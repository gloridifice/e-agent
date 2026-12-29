import { useState, type CSSProperties } from 'react'
import { ArrowUp, ChevronDown, Mic, MessagesSquare, Paperclip, SlidersHorizontal } from 'lucide-react'
import paper from '../../../../crates/e-desktop/assets/attachments/paper.svg'
import archive from '../../../../crates/e-desktop/assets/attachments/archive.svg'
import train from '../../../../crates/e-desktop/assets/gallery/train.jpg'
import beacon from '../../../../crates/e-desktop/assets/gallery/beacon.webp'
import cabin from '../../../../crates/e-desktop/assets/gallery/cabin.webp'
import tower from '../../../../crates/e-desktop/assets/gallery/tower.jpg'
import moon from '../../../../crates/e-desktop/assets/gallery/moon.png'
import { AgentIcon } from '../controls'
import type { defaults } from './catalog'

// Same tilt and exposed height as the desktop attachment deck.
const poses = [[-4, 81], [5, 72], [-6, 87], [7, 77], [-5, 84], [3, 74]]
const trainFile = { src: train, name: 'train.jpg', size: '229 KB' }
const beaconFile = { src: beacon, name: 'beacon.webp', size: '71 KB' }
const sent = [trainFile, beaconFile, { src: cabin, name: 'cabin.webp', size: '73 KB' }]
const draft = [
  { src: tower, name: 'tower.jpg', size: '248 KB' },
  { src: paper, name: '行程.md', size: '2.4 KB' },
  { src: moon, name: 'moon.png', size: '47 KB' },
  trainFile,
  { src: archive, name: '素材.zip', size: '3.1 MB' },
  beaconFile,
]

function Deck({ files, values, highlight }: {
  files: typeof draft
  values: typeof defaults
  highlight?: (id: number) => void
}) {
  return (
    <div className={highlight ? 'deck draft-deck' : 'deck'}>
      {files.map(({ src, name, size }, index) => {
        const [tilt, height] = poses[index % poses.length]
        const photo = values.thumbnails && src !== paper && src !== archive
        const peek = src === archive ? Math.max(86, height) : height
        const badge = values.badges ? peek - 66 : 12
        const style = {
          '--angle': `${values.rotate ? tilt : 0}deg`, '--peek': `${peek}px`, '--badge-top': `${badge}px`,
        } as CSSProperties
        return (
          <div key={name} className="deck-card" style={style} title={name}
            onMouseEnter={() => highlight?.(index + 1)} onMouseLeave={() => highlight?.(0)}>
            <div className="deck-art">
              <img src={photo || src === archive ? src : paper} alt={photo ? name : ''} />
              {!photo && <span className={src === archive ? 'sheet-name archive' : 'sheet-name'}>
                <span>{name}</span><span>{size}</span>
              </span>}
              <span className="file-index">#{index + 1}</span>
            </div>
          </div>
        )
      })}
    </div>
  )
}

export function SentAttachments({ values }: { values: typeof defaults }) {
  return <Deck files={sent} values={values} />
}

export function AttachmentPreview({ values }: { values: typeof defaults }) {
  const [hover, setHover] = useState(0)
  return (
    <div className="e-replica live-sample attachment-sample" role="group" aria-label="附件预览">
      <div className="sample-caption"><MessagesSquare />会话预览</div>
      <div className="sample-messages">
        <div className="sent-example">
          <SentAttachments values={values} />
          <div className="bubble">这三张插画，哪张更适合做旅行手册的封面？</div>
        </div>
        <div>我会选第二张。灯塔的轮廓很清晰，左上角的天空正好可以放标题。</div>
        <Deck files={draft} values={values} highlight={setHover} />
        <div className="composer">
          <div>请按 <span data-active={hover === 2}>#2</span> 的行程排列插画，再从 <span data-active={hover === 5}>#5</span> 里挑一张地图。</div>
          <div className="toolbar" aria-hidden>
            <Paperclip /><i /><AgentIcon agent="codex" /> gpt-5.5 <ChevronDown />
            <SlidersHorizontal /> 完全访问 <ChevronDown /><span className="grow" /><Mic />
            <span className="send"><ArrowUp /></span>
          </div>
        </div>
      </div>
    </div>
  )
}
