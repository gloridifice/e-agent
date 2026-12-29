import { useId, useState } from 'react'
import { Check, ChevronsUpDown, X } from 'lucide-react'

type FontWindow = Window & { queryLocalFonts?: () => Promise<{ family: string }[]> }

export function useLocalFonts() {
  const [families, setFamilies] = useState<string[]>([])
  const [status, setStatus] = useState('')
  const supported = !!(window as FontWindow).queryLocalFonts
  async function load() {
    setStatus('正在读取…')
    try {
      const fonts = await (window as FontWindow).queryLocalFonts!()
      const names = [...new Set(fonts.map(font => font.family))].sort(new Intl.Collator('zh-CN').compare)
      setFamilies(names)
      setStatus(names.length ? `已读取 ${names.length} 种本机字体` : '未找到本机字体')
    } catch {
      setStatus('无法读取本机字体，仍可使用示例字体。')
    }
  }
  return { supported, families, status, load }
}

export function FontPicker({ label, value, options, choose }: {
  label: string; value: string; options: string[]; choose: (value: string) => void
}) {
  const list = useId()
  const [query, setQuery] = useState<string>()
  const [index, setIndex] = useState(0)
  const open = query !== undefined
  const results = options.filter(name => name.toLowerCase().includes(query?.trim().toLowerCase() ?? ''))
  const clearable = options.includes('系统默认') && value !== '系统默认'
  function show() {
    setQuery('')
    setIndex(Math.max(0, options.indexOf(value)))
  }
  function pick(name: string) {
    choose(name)
    setQuery(undefined)
  }
  return <div className="font-picker">
    <input role="combobox" aria-label={label} aria-expanded={open} aria-controls={list} autoComplete="off"
      aria-activedescendant={open && results[index] ? `${list}-${index}` : undefined} value={query ?? value}
      placeholder="搜索字体" onFocus={show} onClick={() => { if (!open) show() }} onBlur={() => setQuery(undefined)}
      onChange={e => { setQuery(e.target.value); setIndex(0) }} onKeyDown={e => {
        if (e.nativeEvent.isComposing || !['Escape', 'ArrowDown', 'ArrowUp', 'Enter'].includes(e.key)) return
        if (!open && e.key === 'Escape') return
        e.preventDefault(); e.stopPropagation()
        if (!open) show()
        else if (e.key === 'Escape') setQuery(undefined)
        else if (e.key === 'Enter') { if (results[index]) pick(results[index]) }
        else if (results.length) setIndex((index + (e.key === 'ArrowDown' ? 1 : -1) + results.length) % results.length)
      }} />
    {!open && clearable && <button aria-label={`清除${label}`} onClick={() => pick('系统默认')}><X /></button>}
    <ChevronsUpDown />
    {open && <div id={list} role="listbox" aria-label={label} onMouseDown={e => e.preventDefault()}>
      {!results.length && <small>未找到字体</small>}
      {results.map((name, i) => <button key={name} id={`${list}-${i}`} role="option" tabIndex={-1}
        ref={el => { if (el && i === index) el.scrollIntoView({ block: 'nearest' }) }}
        aria-selected={name === value} data-active={i === index} onClick={() => pick(name)}>
        {name}{name === value && <Check />}
      </button>)}
    </div>}
  </div>
}
