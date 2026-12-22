import { useLayoutEffect, useRef, useState } from 'react'
import { CopyButton, useText } from './controls'
import type { Diagnostic } from './simulation'

function htmlPage({ text, code }: Diagnostic) {
  const html = text.search(/<(?:html|!doctype\s+html)(?=[\s>])/i)
  if (html < 0) return null
  const explicit = code && /^[1-5]\d\d$/.test(code) ? code : undefined
  const tokens = text.slice(0, html).toLowerCase().split(/[\s:=()[\],]+/).filter(Boolean)
  const status = tokens.find((value, i) => {
    if (!/^[1-5]\d\d$/.test(value)) return false
    const before = tokens[i - 1]
    return before === 'http' || before?.startsWith('http/') || before === 'status'
      || (before === 'code' && tokens[i - 2] === 'status')
      || (Number(value) >= 400 && (i === 0 || before === 'error'))
  })
  return { status: explicit ?? status }
}

export function Failure({ diagnostic }: { diagnostic: Diagnostic }) {
  const t = useText()
  const body = useRef<HTMLDivElement>(null)
  const [expanded, setExpanded] = useState(false)
  const [overflow, setOverflow] = useState(false)
  const html = htmlPage(diagnostic)
  const display = !expanded && html
    ? t('htmlError') + (html.status ? ` (HTTP ${html.status})` : '')
    : diagnostic.text

  useLayoutEffect(() => {
    const el = body.current!
    const measure = () => setOverflow(el.scrollHeight > 3 * parseFloat(getComputedStyle(el).lineHeight))
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(el)
    return () => observer.disconnect()
  }, [display])

  return (
    <div className="transcript-error">
      <div className={expanded ? '' : 'error-clip'}>
        <div ref={body} className="error-text">{display}</div>
      </div>
      {(html || overflow) && (
        <div className="error-actions">
          <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {t(expanded ? 'collapse' : 'errorDetails')}
          </button>
          {expanded && <CopyButton text={diagnostic.text} />}
        </div>
      )}
    </div>
  )
}
