import { useEffect, useState } from 'react'
import { ArrowUpRight, Check, RefreshCw } from 'lucide-react'
import { agentRows, display, language, presets, properties, type defaults } from './catalog'
import { PropertyRow } from './Controls'

const steps = ['语言', 'Agents', '外观', '完成']
const guides: Record<string, string> = {
  codex: 'https://developers.openai.com/codex/cli/', claude: 'https://code.claude.com/docs/en/quickstart',
  cursor: 'https://cursor.com/docs/cli/installation', pi: 'https://pi.dev/', antigravity: 'https://antigravity.google/',
  dsh: 'https://github.com/deepseek-ai/deepseek-harness',
}
const detected = ['pi', 'dsh', 'codex', 'antigravity']
const appearance = properties(display.rows).filter(row => row.id === 'theme' || row.id === 'mode')

export function Setup({ draft, update, cancel, save }: {
  draft: typeof defaults; update: (value: typeof defaults) => void; cancel: () => void; save: () => void
}) {
  const [step, select] = useState(0)
  const [scanning, scan] = useState(false)
  useEffect(() => {
    if (!scanning) return
    const timer = setTimeout(() => scan(false), 700)
    return () => clearTimeout(timer)
  }, [scanning])
  const controls = { values: draft, change: (id: string, value: string | number | boolean) => update({ ...draft, [id]: value }) }
  const enabled = agentRows.filter(row => draft[row.id])
  return <div className="setup-flow">
    <div className="setup-steps">{steps.map((label, index) => <button key={label} aria-current={index === step ? 'step' : undefined}
      onClick={() => select(index)}><span>{index < step ? <Check /> : index + 1}</span>{label}</button>)}</div>
    <div className="setup-content" key={step}>
      {step === 0 && <PropertyRow row={language} {...controls} />}
      {step === 1 && <>
        <div className="row-actions">
          <span role="status">{scanning ? '正在查找本地 CLI…' : `检测到 ${detected.length} 个本地 CLI（模拟）`}</span>
          <button className="action" disabled={scanning} onClick={() => scan(true)}><RefreshCw />重新检测</button>
        </div>
        {agentRows.map(row => <div className="setup-agent" key={row.id} inert={scanning}>
          <PropertyRow row={row} {...controls} />
          <span>{scanning ? '…' : detected.includes(row.id) ? '已检测到' : <>
            <a href={guides[row.id]} target="_blank" rel="noreferrer">安装指南<ArrowUpRight /></a>未检测到
          </>}</span>
        </div>)}
        {!enabled.length && <small>未启用 Agent，暂时无法新建会话。</small>}
      </>}
      {step === 2 && appearance.map(row => <PropertyRow key={row.id} row={row} {...controls} />)}
      {step === 3 && <>
        <h3 className="group-heading">一切就绪</h3>
        {Object.entries({ 语言: draft.language, '已启用的 Agent': enabled.map(row => row.label).join('、') || '无',
          主题颜色: presets[draft.theme as keyof typeof presets], 条目显示模式: draft.mode }).map(([name, value]) =>
          <div className="setup-result" key={name}>{name}<span>{value}</span></div>)}
        {!detected.some(id => draft[id]) && <small>没有启用已检测到的 Agent。</small>}
      </>}
    </div>
    <div className="row-actions">
      {step > 0 && <button className="action" onClick={() => select(step - 1)}>上一步</button>}
      <button className="action" onClick={cancel}>取消</button>
      {step === steps.length - 1 ? <button className="action primary" disabled={scanning} onClick={save}>保存设置</button>
        : <button className="action primary" disabled={step === 1 && scanning} onClick={() => select(step + 1)}>下一步</button>}
    </div>
  </div>
}
