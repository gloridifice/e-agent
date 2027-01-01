import { useId, useState, type ReactNode } from 'react'
import { AudioLines, ChevronDown, ChevronRight, Minus, Plus, RotateCcw, SlidersHorizontal } from 'lucide-react'
import { AgentIcon } from '../controls'
import type { Theme } from '../theme'
import { ThemePicker } from './ThemePicker'
import { changedKeys, typography, type Group, type Parent, type Property } from './catalog'
import { ActivityPreview, sampleFont, TypographyPreview } from './Previews'
import { CorrectionRules, EngineFields } from './Voice'
import { PromptFields, type PromptDraft } from './Prompts'
import { FontPicker, type useLocalFonts } from './FontPicker'
import { DirectoryPicker } from './WorkspaceControls'

type Value = Property['initial']
type Change = (id: string, value: Value) => void

export function SwitchTrack() {
  return <span className="toggle" aria-hidden="true"><i /></span>
}

function Stepper({ label, value, zoom, update }: {
  label: string; value: number; zoom: boolean; update: (value: number) => void
}) {
  const [min, max, step] = zoom ? [75, 200, 5] : [10, 24, 1]
  return (
    <span className="stepper">
      <button aria-label={`减小${label}`} disabled={value <= min} onClick={() => update(value - step)}><Minus /></button>
      <output>{value}{zoom ? '%' : ' px'}</output>
      <button aria-label={`增大${label}`} disabled={value >= max} onClick={() => update(value + step)}><Plus /></button>
    </span>
  )
}

function PasteLimit({ value, change }: { value: string; change: Change }) {
  const [draft, setDraft] = useState(value)
  const [error, setError] = useState(false)
  function commit() {
    const text = draft.trim()
    const bytes = /^\+?\d+$/.test(text) ? BigInt(text) : null
    if (bytes === null || bytes > 9_223_372_036_854_775_807n) return setError(true)
    setDraft(String(bytes))
    change('paste', String(bytes))
  }
  return <div className="paste">
    <input inputMode="numeric" aria-label="转为文本文件的阈值（字节）" aria-invalid={error} autoComplete="off"
      onBlur={commit} onKeyDown={e => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) commit() }}
      value={draft} onChange={e => { setDraft(e.target.value); setError(false) }} />
    {error && <small role="alert">请输入有效的非负整数字节数</small>}
  </div>
}

function FontPreview({ values }: { values: Record<string, Value> }) {
  return <div className="typography-preview">
    <div>
      <span style={sampleFont(values, 'regular')}>Aa 字体预览</span>
      <span style={sampleFont(values, 'mono')}>iIl1  0O  {'{ }'}  中文</span>
    </div>
  </div>
}

type Controls = { values: Record<string, Value>; change: Change; promptDraft?: PromptDraft }

export function PropertyGroup({ group, values, change, reset, fonts }: Controls & {
  group: Group; reset: (keys: string[]) => void; fonts: ReturnType<typeof useLocalFonts>
}) {
  const { icon: Icon, children } = group
  const changes = changedKeys(typography.children, values)
  const fields = children.filter(row => row.control !== 'zoom')
  const zoom = children.filter(row => row.control === 'zoom')
  function render(row: Property) {
    const field = row.options && fonts.families.length
      ? { ...row, options: [...new Set([...row.options, ...fonts.families])] } : row
    return <PropertyRow key={row.id} row={field} values={values} change={change} />
  }
  return (
    <details className="branch" data-group={group.id} onToggle={e => {
      if (e.currentTarget.open) e.currentTarget.scrollIntoView({ block: 'nearest' })
    }}>
      <summary className="property">
        <Icon />
        <strong>{group.label}</strong>
        <span className="summary-value">
          {values.regular} · {values.regularSize} px<span />{values.mono} · {values.monoSize} px
          <ChevronRight />
        </span>
      </summary>
      <div className="type-actions">
        {fonts.supported && !fonts.families.length && <button disabled={fonts.status === '正在读取…'} onClick={fonts.load}>读取本机字体</button>}
        {fonts.status && <small role="status">{fonts.status}</small>}
        <button disabled={!changes.length} onClick={() => reset(changes)}><RotateCcw />恢复默认字体和缩放</button>
      </div>
      <div className="type-branch">
        <div className="branches">
          {!!fields.length && <div className="font-fields">
            {fields.map(render)}
            <FontPreview values={values} />
          </div>}
          {!!zoom.length && <div className="zoom-fields">{zoom.map(render)}</div>}
        </div>
        <TypographyPreview values={values} />
      </div>
    </details>
  )
}

function NotificationOptions({ sound }: { sound: boolean }) {
  const [tested, test] = useState(false)
  const [soft, setSoft] = useState(false)
  const [volume, setVolume] = useState(80)
  const preview = <button className="action" onClick={() => test(true)}>{sound ? '试听' : '发送测试通知'}</button>
  if (!sound) return <div className="property" tabIndex={0} aria-description="发送测试通知可检查系统权限">
    <span>通知权限{tested && <small role="status">系统通知已允许（模拟）</small>}</span>{preview}
  </div>
  return <>
    <div className="property"><AudioLines /><span>提示音</span><div className="row-actions">
      <div className="segments"><button aria-pressed={!soft} onClick={() => setSoft(false)}>清脆</button>
        <button aria-pressed={soft} onClick={() => setSoft(true)}>柔和</button></div>{preview}
      {tested && <small role="status">已模拟试听</small>}
    </div></div>
    <div className="property"><SlidersHorizontal /><span>音量</span><span className="stepper">
      <button aria-label="降低音量" disabled={!volume} onClick={() => setVolume(volume - 5)}><Minus /></button>
      <output>{volume}%</output>
      <button aria-label="提高音量" disabled={volume === 100} onClick={() => setVolume(volume + 5)}><Plus /></button>
    </span></div>
  </>
}

function DependentRow({ row, values, change, copy, editor, promptDraft, tip }: Controls & {
  row: Parent; copy: ReactNode; editor: ReactNode; tip?: string
}) {
  const [expanded, setExpanded] = useState(true)
  const branchId = useId()
  const active = row.activeWhen === undefined || values[row.id] === row.activeWhen
  const showFields = active || row.inactive === 'disable'
  const render = (child: Property) => <PropertyRow key={child.id} row={child} values={values} change={change} />
  const preview = row.id === 'mode' ? <ActivityPreview values={values} /> : null
  if ((!showFields && !preview) || (row.id === 'alerts' && values.alerts === '关闭')) {
    return <div className="property" data-row={row.id} aria-description={tip}>{copy}{editor}</div>
  }
  return (
    <div className="branch" data-group={row.id}>
      <div className="property controller" data-row={row.id} aria-description={tip}>
        <button className="branch-trigger" aria-label={row.label} aria-description={tip}
          aria-expanded={expanded} aria-controls={branchId} onClick={() => setExpanded(!expanded)}>
          {copy}<ChevronRight className="chevron" />
        </button>
        {editor}
      </div>
      <div className="branches" id={branchId} hidden={!expanded}>
        {promptDraft ? <PromptFields rows={row.children} values={values} change={change} render={render} draft={promptDraft} /> : (
          <div className="dependent-fields">
            {preview}
            {row.control === 'engine'
              ? <EngineFields fields={row.children} values={values} change={change} />
              : <fieldset disabled={!active && !preview} aria-label={row.label}>
                {row.children.filter(field => showFields || field.id === 'overview').map(render)}
                {row.id === 'alerts' && <NotificationOptions key={String(values.alerts)} sound={values.alerts === '仅声音提示'} />}
              </fieldset>}
          </div>
        )}
      </div>
    </div>
  )
}

export function PropertyRow({ row, values, change, systemMotion = false, promptDraft }: Controls & {
  row: Property | Parent; systemMotion?: boolean
}) {
  const { id, icon: Icon, label, control, options } = row
  const locked = id === 'motion' && systemMotion
  const value = locked || values[id]
  if (id === 'service') return <><h3 className="group-heading">{label}</h3><p>{value}</p></>
  if (control === 'themes') return <ThemePicker value={value as Theme} change={change} />
  let help = locked ? '跟随系统' : row.help
  if (typeof Icon === 'string' && !value) help = '与终端共用。停用后不再自动检查模型，不影响已有会话。'
  if (id === 'permission') {
    const effect = value === '完全访问' ? '允许无人值守执行工具。' : value === '自动审批（实验性）' ? '优先使用 Agent 原生审查。' : '由你回答授权请求。'
    help = effect + row.help
  }
  if (id === 'mode' && value !== '标准') help = '按顺序合并相邻的同类操作，显示累计耗时。点击条目查看明细。'
  if (control === 'engine') {
    if (value === '云端 API') help = '录音结束后，音频和词典会发送到指定接口。仅填写环境变量名，不要粘贴密钥。'
    else if (value === 'SenseVoice') help = '中文、粤语、英语、日语和韩语 · 本地 CPU · 不使用自定义词典'
    else help = '多语言识别 · 本地 CPU · 支持自定义词典'
  }
  if (id === 'correction' && value === 'DeepSeek') help = '即使离线识别，也会将识别文本、词典和规则发给 DeepSeek Flash。不发送音频或附件。远程会话只插入原文。'
  if (id === 'vocabulary' && values.engine === 'SenseVoice') help = '用逗号分隔。SenseVoice 识别不使用词典，校正仍可使用。'
  if (control === 'rules') return <CorrectionRules label={label} value={String(value)} change={v => change(id, v)} />
  const inline = locked || (control === 'engine' && value === '云端 API') || (id === 'correction' && value === 'DeepSeek')
  const tip = inline ? undefined : help
  const copy = <>
    {typeof Icon === 'string' ? <AgentIcon agent={Icon} /> : <Icon />}
    <span className="copy"><strong>{label}</strong>{inline && <small>{help}</small>}</span>
  </>
  const parent = 'children' in row
  function editor() {
    if (typeof value === 'boolean') return (
      <button className={parent ? 'parent-switch' : 'property'} role="switch" aria-label={label}
        aria-checked={value} aria-description={tip} data-row={id} disabled={locked} onClick={() => change(id, !value)}>
        {!parent && copy}<SwitchTrack />
      </button>
    )
    if (id === 'temp') return <DirectoryPicker value={String(value)} choose={v => change(id, v)} />
    if (control === 'path') return <input className="path-input" aria-label={label} value={String(value)}
      placeholder="C:\Tools\shell.exe" spellCheck={false} onChange={e => change(id, e.target.value)} />
    if (control === 'args') return <textarea className="shell-editor" aria-label={label} rows={3} value={String(value)}
      placeholder={'-NoLogo\n-NoProfile'} spellCheck={false} onChange={e => change(id, e.target.value)} />
    if (id === 'vocabulary') return <input className="voice-text vocabulary" aria-label={label} placeholder="例如：GPUI, Rust, e-agent"
      value={String(value)} onChange={e => change(id, e.target.value)} />
    if (control === 'select') return <label className="select">
      <select aria-label={label} value={String(value)} onChange={e => change(id, e.target.value)}>
        {options?.map(option => <option key={option}>{option}</option>)}
      </select><ChevronDown />
    </label>
    if (control === 'paste') return <PasteLimit key={String(value)} value={String(value)} change={change} />
    if (control === 'zoom') return <Stepper label={label} value={Number(value)} zoom update={v => change(id, v)} />
    if (!options) return <span className="value">{value}</span>
    if (control === 'segments' || control === 'engine') return (
      <div className={control === 'engine' ? 'segments engines' : control} role="group" aria-label={label}>
        {options.map(option => (
          <button key={option} aria-pressed={value === option} onClick={() => change(id, option)}>{option}</button>
        ))}
      </div>
    )
    return <div className="font-controls">
      <FontPicker label={label} value={String(value)} options={options} choose={font => change(id, font)} />
      {control === 'font' && <Stepper label={label + '字号'} value={Number(values[id + 'Size'])} zoom={false} update={v => change(id + 'Size', v)} />}
    </div>
  }
  if (parent) return <DependentRow tip={tip} promptDraft={promptDraft} row={row} values={values} change={change} copy={copy} editor={editor()} />
  if (typeof value === 'boolean') return editor()
  return <div className="property" data-row={id} aria-description={tip} tabIndex={tip ? 0 : undefined}>{copy}{editor()}</div>
}
