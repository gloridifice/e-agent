import { X } from 'lucide-react'
import { Clock, duration, useText } from '../controls'
import type { Activity } from '../simulation'
import { offset } from './traces'

export function TracePreview({ value, close, zoom }: {
  value: Activity
  close: () => void
  zoom: (url: string) => void
}) {
  const t = useText()
  const { trace, image, label, timing } = value
  return (
    <>
      <div className="preview-head">
        <span title={label}>{label}</span>
        <button className="icon" title={t.copy("关闭", "Close")} onClick={close}><X /></button>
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
            <span>{t.copy("开始于 +", "Started at +")}{offset(trace.startMs)}</span>
            {trace.failed && <span className="error">{t.copy("失败", "Failed")}</span>}
            {timing === 'Running' && value.startedAt !== undefined && (
              <Clock key={value.startedAt} start={value.startedAt} label={t.copy("运行中", "Running")} />
            )}
            {timing && timing !== 'Running' && <time>{duration(timing.Finished)}</time>}
          </div>
        )}
      </div>
    </>
  )
}
