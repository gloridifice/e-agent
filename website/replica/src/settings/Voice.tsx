import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { Check, ChevronRight, Download, FolderOpen, Pause, Play, Trash2 } from 'lucide-react'
import { models, type defaults, type Property } from './catalog'
import './voice.css'

type Model = keyof typeof models
type Transfer = { model: Model; progress: number; paused: boolean; failed?: boolean }

function validMirror(value: string) {
  if (!value.trim()) return true
  try {
    const url = new URL(value)
    return url.protocol === 'https:' && !url.username && !url.password && !url.search && !url.hash
  } catch { return false }
}
type Props = { values: typeof defaults; change: (id: string, value: string) => void }

function useModelLibrary() {
  const [installed, setInstalled] = useState<Model[]>([])
  const [transfer, setTransfer] = useState<Transfer>()
  const running = transfer && !transfer.paused
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setTransfer(current => current && !current.paused
      ? { ...current, progress: current.progress + 2 } : current), 200)
    return () => clearInterval(timer)
  }, [running])
  useEffect(() => {
    if (!transfer || transfer.progress < 100) return
    setInstalled(old => [...old, transfer.model])
    setTransfer(undefined)
  }, [transfer])
  return { installed, setInstalled, transfer, setTransfer }
}
const Library = createContext<ReturnType<typeof useModelLibrary> | null>(null)

export function ModelLibrary({ children }: { children: ReactNode }) {
  const library = useModelLibrary()
  return <Library.Provider value={library}>{children}</Library.Provider>
}

function LocalModels({ values, change }: Props) {
  const { installed, setInstalled, transfer, setTransfer } = useContext(Library)!
  const [confirm, setConfirm] = useState<'one' | 'all'>()
  const [folder, showFolder] = useState(false)
  const [notice, setNotice] = useState('')
  const sense = values.engine === 'SenseVoice'
  const selected = (sense ? values.sense : values.whisper) as Model
  const local = (Object.keys(models) as Model[]).filter(name => name.startsWith('SenseVoice') === sense)
  const usage = local.reduce((sum, name) => sum + (installed.includes(name) ? models[name] : 0), 0)
  const ready = installed.includes(selected)
  function download() {
    const failed = !validMirror(String(values.mirror))
    setNotice('')
    setConfirm(undefined)
    setTransfer({ model: transfer?.model ?? selected, progress: transfer?.progress ?? 0, paused: failed, failed })
  }
  return <>
    <div className="model-row">
      <div className="choices" role="group" aria-label={`${values.engine} 模型`}>
        {local.map(name => <button key={name} aria-pressed={name === selected} onClick={() => {
          if (!sense) change('whisper', name)
          setConfirm(undefined)
        }}><span><Check /></span>{name} · {models[name]} MB{installed.includes(name) && ' · 已安装'}</button>)}
      </div>
      {!transfer && (ready ? <span className="installed"><Check />已下载</span> :
        <button className="action primary" onClick={download}>
          <Download />下载模型 {models[selected]} MB
        </button>)}
    </div>
    {transfer && <>
      <div className="model-row" aria-label="模拟下载">
        {transfer.failed ? <>
          <span role="alert">{transfer.model} 下载失败，请使用有效的 HTTPS 镜像前缀。</span>
          <button className="action primary" onClick={download}>重新下载</button>
        </> : <>
          <span>{transfer.model} · {transfer.paused ? '已暂停' : '模拟下载中'} {transfer.progress}%</span>
          <progress max={100} value={transfer.progress} />
          <span>{Math.round(models[transfer.model] * transfer.progress / 100)} / {models[transfer.model]} MB</span>
          {transfer.paused ? <button className="action" onClick={download}><Play />继续下载</button>
            : <button className="action" onClick={() => setTransfer({ ...transfer, paused: true })}><Pause />暂停</button>}
        </>}
        <button className="action" onClick={() => { setTransfer(undefined); setNotice('已取消并清理') }}>取消并清理</button>
      </div>
      <small>{usage ? `已占用 ${usage} MB · ` : ''}{!transfer.paused && <>{models[transfer.model] / 10} MB/s · 约剩 {Math.ceil((100 - transfer.progress) / 10)} 秒 · 关闭设置后仍会在后台模拟下载。</>}</small>
    </>}
    {notice && <small role="status">{notice}</small>}
    {!!usage && !transfer && <div className="model-row">
      <span>已占用 {usage} MB</span>
      {confirm ? <>
        <span>{confirm === 'one' ? '确认删除所选模型？' : '确认删除此引擎的所有模型？'}</span>
        <button className="action danger" onClick={() => {
          setInstalled(installed.filter(name => confirm === 'one' ? name !== selected : !local.includes(name)))
          setNotice('已删除模型')
          setConfirm(undefined)
        }}>确认删除</button>
        <button className="action" onClick={() => setConfirm(undefined)}>取消</button>
      </> : <>
        {ready && <button className="action danger" onClick={() => setConfirm('one')}><Trash2 />删除模型</button>}
        {!sense && <button className="action danger" onClick={() => setConfirm('all')}>删除此引擎的全部模型</button>}
        <button className="action" aria-expanded={folder} onClick={() => showFolder(!folder)}><FolderOpen />打开目录</button>
      </>}
    </div>}
    {folder && !!usage && <small>模拟目录 voice-models / {installed.filter(name => local.includes(name)).join('、')}</small>}
  </>
}

export function EngineFields({ fields, values, change, searching }: Props & { fields: Property[]; searching: boolean }) {
  const cloud = values.engine === '云端 API'
  const model = values.engine === 'Whisper' ? 'whisper' : 'sense'
  const mirror = fields.find(field => field.id === 'mirror')
  const api = fields.filter(field => ['endpoint', 'cloudModel', 'keyEnv'].includes(field.id))
  const local = fields.some(field => field.id === model)
  const input = (field: Property) => <input className="voice-text" autoComplete="off" spellCheck={false}
    aria-label={field.label} value={String(values[field.id])} onChange={e => change(field.id, e.target.value)} />
  return <div className="engine-fields">
    {cloud ? <>
      {!api.length && <small>选择本地识别引擎以配置模型和下载镜像。</small>}
      {api.map(field => <label key={field.id}>{field.label}{input(field)}</label>)}
    </> : <>
      {local && <LocalModels key={String(values[model])} values={values} change={change} />}
      {mirror && <details className="mirror" open={searching}>
        <summary><ChevronRight />{mirror.label}{!!String(values.mirror).trim() && <span>已配置</span>}</summary>
        {input(mirror)}<small>{mirror.help}</small>
      </details>}
      {!local && !mirror && <small>请切换到 {api.length ? '云端 API' : model === 'sense' ? 'Whisper' : 'SenseVoice'} 以配置此项。</small>}
    </>}
  </div>
}

export function CorrectionRules({ label, value, change }: { label: string; value: string; change: (value: string) => void }) {
  const [test, setTest] = useState<'idle' | 'busy' | 'done' | 'offline'>('idle')
  useEffect(() => {
    if (test !== 'busy') return
    const timer = setTimeout(() => setTest(navigator.onLine ? 'done' : 'offline'), 650)
    return () => clearTimeout(timer)
  }, [test])
  return <div className="correction-fields">
    <label>{label}<textarea className="voice-text" rows={3} placeholder="例如：保留英文技术术语，补全中文标点。"
      value={value} onChange={e => change(e.target.value)} /></label>
    <div className="model-row">
      <button className="action" disabled={test === 'busy'} onClick={() => setTest('busy')}>{test === 'busy' ? '正在测试连接…' : '测试连接'}</button>
      {test === 'offline' ? <small role="alert">当前离线，模拟连接失败。联网后可重试。</small>
        : <small role="status">{test === 'done' ? '模拟测试通过，未连接 DeepSeek。' : '演示不访问网络或系统凭据。连接测试只使用示例文本，不发送对话、草稿、词典或规则。'}</small>}
    </div>
  </div>
}
