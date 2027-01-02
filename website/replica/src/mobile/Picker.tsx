import { ArrowLeft, Check, ChevronRight, X } from 'lucide-react'
import { useState, type ReactNode } from 'react'

const marks = import.meta.glob('../../../../crates/e-native-ui/assets/agents/*.svg', {
  eager: true, query: '?url', import: 'default',
})
const agents = [
  { id: 'pi', name: 'pi', providers: ['openai', 'anthropic', 'google', 'fixture'] },
  { id: 'codex', name: 'codex', providers: ['openai'] },
  { id: 'antigravity', name: 'antigravity', providers: ['google'] },
  { id: 'claude', name: 'Claude Code', providers: ['anthropic'] },
  { id: 'cursor', name: 'Cursor', providers: ['openai', 'anthropic'] },
  { id: 'dsh', name: 'dsh', providers: ['deepseek'] },
]
const models: Record<string, string[]> = {
  openai: ['gpt-5.4', 'gpt-5.4-mini', 'gpt-5.3-codex'],
  anthropic: ['claude-sonnet-4-6', 'claude-opus-4-6'],
  google: ['gemini-3.1-pro', 'gemini-3-flash'],
  deepseek: ['deepseek-chat', 'deepseek-reasoner'],
  fixture: ['sample', 'alternate'],
}
export type Route = { agent: string; provider?: string; model?: string; effort?: string }
export const initialRoute: Route = { agent: 'pi', provider: 'openai', model: 'gpt-5.4', effort: 'High' }
export const agentName = (id: string) => agents.find(a => a.id === id)!.name
export const modelName = (r: Route) => r.model ? `${r.provider}/${r.model}${r.effort ? ` · ${r.effort}` : ''}` : 'Default'

export function Mark({ agent, size }: { agent: string; size: number }) {
  const url = marks[`../../../../crates/e-native-ui/assets/agents/${agent}.svg`]
  return <span className="agent-mark" style={{ width: size, height: size, maskImage: `url("${url}")` }} />
}

export function Sheet({ title, close, children }: {
  title: string; close: () => void; children: ReactNode
}) {
  return <div className="shade" onClick={e => { if (e.target === e.currentTarget) close() }}>
    <section role="dialog" aria-label={title} className="sheet">
      <header>
        <h2>{title}</h2>
        <button className="icon-action" aria-label="Close" onClick={close}><X /></button>
      </header>
      {children}
    </section>
  </div>
}

export function Picker({ route, choose, close }: {
  route: Route; choose: (route: Route) => void; close: () => void
}) {
  const [agent, setAgent] = useState(route.agent)
  const [provider, setProvider] = useState<string>()
  const [model, setModel] = useState<string>()
  const title = model ? 'Thinking effort' : provider ? 'Models' : 'Providers'
  const current = agent === route.agent && (!provider || provider === route.provider) && (!model || model === route.model)
  const options = model ? ['Default', 'Low', 'Medium', 'High'] : provider ? models[provider] :
    [...agents.find(a => a.id === agent)!.providers, 'Agent default']
  const selected = model ? route.effort ?? 'Default' : provider ? route.model : route.provider ?? 'Agent default'
  function select(value: string) {
    if (model) choose({ agent, provider, model, effort: value === 'Default' ? undefined : value })
    else if (provider && value === 'alternate') choose({ agent, provider, model: value })
    else if (provider) setModel(value)
    else if (value === 'Agent default') choose({ agent })
    else setProvider(value)
  }
  return <Sheet title={title} close={close}>
    <div className="picker">
      {provider ? <button className="icon-action picker-back" aria-label="Back" onClick={() => model ? setModel(undefined) : setProvider(undefined)}>
        <ArrowLeft size={22} />
      </button> : <div className="agents stack">
        {agents.map(a => <button className="icon-action" key={a.id} aria-label={a.name} aria-pressed={agent === a.id} onClick={() => setAgent(a.id)}>
          <Mark agent={a.id} size={24} />
        </button>)}
      </div>}
      <div className="options stack" key={`${agent}-${title}`}>
        <small className={model ? 'condensed' : undefined}>{model ? `${provider} / ${model}` : provider ? `${agentName(agent)} · ${provider}` : agentName(agent)}</small>
        {options.map(value => <button key={value} className="raised" aria-pressed={current && selected === value} onClick={() => select(value)}>
          <span className={provider && !model ? 'grow condensed' : 'grow'}>{value}</span>
          {current && selected === value && <Check size={18} className="accent" />}
          {!model && value !== 'Agent default' && value !== 'alternate' && <ChevronRight size={16} />}
        </button>)}
      </div>
    </div>
  </Sheet>
}
