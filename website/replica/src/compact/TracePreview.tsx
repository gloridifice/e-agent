import { useContext } from 'react'
import { X } from 'lucide-react'
import { Clock, duration } from '../controls'
import type { Activity } from '../simulation'
import { Layout } from './CompactActivities'
import { offset } from './traces'

export function TracePreview({ value, close, zoom }: {
  value: Activity
  close: () => void
  zoom: (url: string) => void
}) {
  const { zh } = useContext(Layout)
  const { trace, image, label, timing } = value
  return (
    <>
      <div className="preview-head">
        <span title={label}>{label}</span>
        <button className="icon" title={zh ? '关闭' : 'Close'} onClick={close}><X /></button>
      </div>
      <div className="step-preview">
        {image && (
          <button className="preview-image" onClick={() => zoom(image)}>
            <img src={image} alt={label} />
          </button>
        )}
        {trace && (
          <div className="preview-call">
            <span className="ordinal">#{trace.position}</span>
            <span>{zh ? '开始于 +' : 'Started at +'}{offset(trace.startMs)}</span>
            {trace.failed && <span className="error">{zh ? '失败' : 'Failed'}</span>}
            {timing === 'Running' && value.startedAt !== undefined && (
              <Clock key={value.startedAt} start={value.startedAt} label={zh ? '运行中' : 'Running'} />
            )}
            {timing && timing !== 'Running' && <time>{duration(timing.Finished)}</time>}
          </div>
        )}
      </div>
    </>
  )
}
