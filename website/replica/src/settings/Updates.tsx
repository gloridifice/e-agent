import { useEffect, useRef, useState } from 'react'
import { AppWindow, ArrowUpRight, ChevronRight, Folder, RefreshCw, X } from 'lucide-react'
import { version } from 'desktop:settings'
import type { Property } from './catalog'
import './updates.css'

const managedSetup = { managed: true, guide: '可在应用内更新。获取更新包后会自动验证，确认重启后自动安装。' }
const portableGuide = '退出应用并停止本地服务后，更新整个便携包，保留已有的私有数据目录。'
const installations = {
  'Windows 便携版': { channel: 'Release', guide: portableGuide },
  'Windows 安装程序（含 WinGet）': { channel: 'Release', ...managedSetup },
  'Windows 安装程序': { channel: 'Preview', ...managedSetup },
  '本地更新包': { channel: '本地测试包', source: 'Windows 安装程序', ...managedSetup },
  '手动更新的安装版': { channel: 'Release', source: 'Windows 安装程序（含 WinGet）', guide: '当前无法在应用内更新。请退出应用，再运行同一发布通道的新版安装程序。' },
  '本地构建（Cargo）': { channel: 'Debug', guide: '请更新源码并重新构建桌面端和本地服务。检查更新只比较发布版本。' },
  '未识别': { channel: 'Release', guide: '请通过原安装渠道更新桌面端及其随附的本地服务。' },
  '原生演示模式': { channel: 'Release', source: 'Windows 便携版', guide: portableGuide },
}
const blockers: Record<string, string> = {
  '活动任务': '请等待活动任务结束，当前任务数：2', '其他客户端': '请关闭其他连接到本地服务的窗口、终端或远程客户端。',
  '安装目录不符': '本地服务来自其他安装目录。', '服务不可用': '无法检查本地服务。请重新打开更新菜单重试。',
  '终端面板': '请先关闭终端面板。', '未完成的操作': '请先完成当前操作。', '无法恢复的草稿': '部分草稿无法在重启后恢复，请先另行保存。',
  '会话处理中': '请先等会话工作结束，并处理待确认项或正在编辑的输入。',
}
const nextVersion = version.replace(/\d+$/, patch => String(Number(patch) + 1))
type Installation = keyof typeof installations
type Phase = 'idle' | 'checking' | 'offline' | 'current' | 'available' | 'transfer' | 'retry' | 'verify' | 'ready' | 'restarting' | 'failed' | 'installed'

export function useUpdates() {
  const primary = useRef<HTMLButtonElement>(null)
  const [installation, setInstallation] = useState<Installation>('Windows 便携版')
  const [result, setResult] = useState('无新版本')
  const [session, setSession] = useState('本地会话')
  const [phase, setPhase] = useState<Phase>('idle')
  const [progress, setProgress] = useState(0)
  const local = installation === '本地更新包'
  const managed = 'managed' in installations[installation]
  const [installed, setInstalled] = useState(false)
  const demo = installation === '原生演示模式'
  const tag = `v${nextVersion}${installation === 'Windows 安装程序' ? '-preview' : ''}`
  const busy = ['checking', 'transfer', 'verify', 'restarting'].includes(phase)
  useEffect(() => {
    if (!busy) return
    const timer = setTimeout(() => {
      if (phase === 'checking') {
        if ((!local && !navigator.onLine) || result === '检查失败') setPhase('offline')
        else setPhase(installed || result === '无新版本' ? 'current' : 'available')
      } else if (phase === 'transfer') {
        if ((!local && !navigator.onLine) || (result === '传输中断' && progress === 40)) setPhase('retry')
        else if (progress === 100) setPhase('verify')
        else setProgress(progress + 10)
      } else if (phase === 'verify') setPhase('ready')
      else if (result === '重启失败') setPhase('failed')
      else {
        setInstalled(true)
        setResult('无新版本')
        setPhase('installed')
      }
    }, phase === 'transfer' ? 150 : 750)
    return () => clearTimeout(timer)
  }, [phase, busy, progress, local, result, installed])
  function configure(next: Installation, outcome: string) {
    setInstalled(false)
    setInstallation(next)
    setResult(outcome)
    setSession('本地会话')
    setPhase('idle')
  }
  function advance() {
    if (managed && (phase === 'available' || phase === 'retry')) {
      if (phase === 'retry' && result === '传输中断') setResult('有新版本')
      setProgress(0)
      setPhase('transfer')
    } else setPhase('checking')
  }
  const check = '检查更新'
  const actions: Record<Phase, [string, string]> = {
    idle: [check, demo ? '演示模式下不联网检查更新。' : ''], checking: ['正在检查…', ''],
    current: [check, managed ? '已是最新版本。' : '未发现更新版本（模拟结果）。'],
    offline: [check, navigator.onLine ? '检查失败：无法获取版本信息。' : '检查失败：当前离线（模拟结果）。'],
    available: [managed ? local ? '复制更新' : '下载更新' : check, `发现新版本 ${tag}`],
    transfer: [local ? '正在复制…' : '正在下载…', `${progress}%`], retry: ['重试', '传输中断，请重试。'],
    verify: ['正在验证…', ''], ready: ['选择重启方式', `更新已验证 ${tag}`], restarting: ['正在重启…', ''],
    failed: [check, '更新不可用：无法启动安装程序。'], installed: [check, '模拟更新完成，未实际重启。'],
  }
  const [label, status] = actions[phase]
  return { primary, installation, installed, configure, result, session, setSession, managed, demo, local, tag, label, status,
    phase, progress, advance, busy, restart: () => setPhase('restarting') }
}

type Update = ReturnType<typeof useUpdates>

function RestartOptions({ update, dismiss }: { update: Update; dismiss: () => void }) {
  const modal = useRef<HTMLDialogElement>(null)
  const { tag, session, local } = update
  const [checking, setChecking] = useState(!local)
  useEffect(() => {
    modal.current?.showModal()
    const timer = setTimeout(() => setChecking(false), 450)
    return () => clearTimeout(timer)
  }, [])
  const blocked = checking ? '正在检查本地服务…' : blockers[session]
  const skip = '重启并不自动恢复会话'
  const choices = blocked ? [] : session === '无会话' ? ['重启并更新'] : session === '远程会话' ? [skip] : ['重启并自动恢复会话', skip]
  return <dialog ref={modal} className="restart-options" aria-label="选择重启方式" onClose={e => { e.stopPropagation(); dismiss() }}
    onCancel={e => e.stopPropagation()} onKeyDown={e => {
      e.stopPropagation()
      if (e.key === 'Escape') { e.preventDefault(); modal.current?.close() }
      if (choices.length && ['ArrowDown', 'ArrowUp'].includes(e.key)) {
        e.preventDefault()
        const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('.restart-choice')]
        const index = items.indexOf(e.target as HTMLButtonElement)
        items[index < 0 ? 0 : (index + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length].focus()
      }
    }}>
    <strong>更新已验证 · {tag}</strong>
    <button className="close" aria-label="取消重启" onClick={() => modal.current?.close()}><X /></button>
    <p>{local ? '只重启桌面，服务和数据不变。' : '更新将重启本地服务。'}</p>
    {blocked ? <small role="status">{blocked}</small> : session === '远程会话' && <small>远程会话标签页不会自动恢复。</small>}
    {choices.map(choice => <button className="restart-choice" key={choice} onClick={() => {
      modal.current?.close()
      update.restart()
    }}><RefreshCw />{choice}</button>)}
  </dialog>
}

export function Updates({ update, fields, guardRestart }: { update: Update; fields: Property[]; guardRestart?: () => void }) {
  const [confirm, setConfirm] = useState(false)
  const { installation, managed, result, phase, busy, demo } = update
  const source = installations[installation]
  const has = (id: string) => fields.some(field => field.id === id)
  const outcomes = ['无新版本', '有新版本', '检查失败', ...(managed ? ['传输中断', '重启失败'] : [])]
  return <div className="update-actions">
    <h3 className="group-heading">e Desktop</h3>
    {has('build') && <div className="property"><AppWindow /><strong>当前构建</strong>
      <span className="value">{update.installed ? update.tag : `v${version}`} · {source.channel}（模拟）</span></div>}
    {has('source') && <div className="property"><Folder /><strong>安装来源</strong>
      <span className="value">{'source' in source ? source.source : installation}</span></div>}
    {has('advice') && <>
      <h3 className="group-heading">更新建议</h3><p>{source.guide}</p>
      <div className="row-actions">
        <button ref={update.primary} className="action primary" disabled={busy || demo} onClick={() => {
          if (phase !== 'ready') update.advance()
          else if (guardRestart) guardRestart()
          else setConfirm(true)
        }}><RefreshCw />{update.label}</button>
        {!managed && !demo && <a className="action" href="https://github.com/gloridifice/e-agent/releases" target="_blank" rel="noreferrer">查看发布版本<ArrowUpRight /></a>}
        {phase === 'transfer' && <progress max={100} value={update.progress} />}
        <small role="status">{update.status}</small>
      </div>
    </>}
    <details className="update-fixtures">
      <summary><ChevronRight />切换模拟场景</summary>
      <div className="row-actions">
        <label>安装环境<select value={installation} disabled={busy} onChange={e => update.configure(e.target.value as Installation, '有新版本')}>
          {Object.keys(installations).map(name => <option key={name}>{name}</option>)}
        </select></label>
        {!demo && <label>更新结果<select value={result} disabled={busy} onChange={e => update.configure(installation, e.target.value)}>
          {outcomes.map(name => <option key={name}>{name}</option>)}
        </select></label>}
        {managed && <label>重启时的状态<select value={update.session} disabled={busy} onChange={e => update.setSession(e.target.value)}>
          {['本地会话', '无会话', '远程会话', ...Object.keys(blockers)].map(name => <option key={name}>{name}</option>)}
        </select></label>}
      </div>
      <small>仅演示状态变化，不联网检查、下载或重启。</small>
    </details>
    {confirm && <RestartOptions update={update} dismiss={() => { setConfirm(false); update.primary.current?.focus() }} />}
  </div>
}
