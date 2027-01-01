import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  ArrowLeft, Ban, ChevronRight, Copy, Eye, EyeOff, Folder, Globe, Link, Lock, Minus, Monitor, MonitorSmartphone,
  MonitorUp, Plus, RefreshCw, Trash, Unplug, X, type LucideIcon,
} from 'lucide-react'
import { SwitchTrack } from './Controls'
import './devices.css'

const sections = {
  connect: ['连接设备', Globe], share: ['共享本机', MonitorUp], devices: ['设备管理', MonitorSmartphone], blocked: ['黑名单', Ban],
} as const
type Page = keyof typeof sections
const pages = Object.keys(sections) as Page[]
export function devicePage(hash: string) {
  return hash === '#request' ? 'devices' : pages.find(page => hash === '#' + page)
}

const nearby = [['Design-PC', '192.168.1.21:8443'], ['Dev-Laptop', '192.168.1.36:8443']]
const projects = ['e-agent-tui', 'doco', 'ferra-theme', 'workspaces/client-prototypes/desktop/examples/settings/desktop-demo']
const warning = '开启后，重启将自动恢复共享。本地项目默认共享，不受沙箱保护。\n访客可通过 Agent 在本机执行命令。'
const pin = '1B:54:CE:3D:F7:81:98:24:56:01:65:91:BB:C3:52:2F:AE:91:82:8D:51:97:48:C4:08:8C:21:95:EB:7D:F1:90'

function IconButton({ icon: Icon, title, click }: { icon: LucideIcon; title: string; click: () => void }) {
  return <button className="icon-action" aria-label={title} data-tip={title} onClick={click}><Icon /></button>
}
function CopyButton({ text }: { text: string }) {
  const [notice, setNotice] = useState('')
  useEffect(() => {
    if (!notice) return
    const timer = setTimeout(() => setNotice(''), 1600)
    return () => clearTimeout(timer)
  }, [notice])
  return <button className="icon-action" aria-label="复制" data-tip="复制" onClick={async () => {
    try { await navigator.clipboard.writeText(text); setNotice('已复制') } catch { setNotice('无法复制') }
  }}><Copy />{notice && <span role="status">{notice}</span>}</button>
}
function Identity({ name, path }: { name: string; path: string }) {
  const tail = path.slice(-Math.min(20, Math.floor(path.length / 2)))
  return <span className="identity" data-tip={path} aria-label={`${name} · ${path}`}>
    <span>{name}</span><small><span>{path.slice(0, -tail.length)}</span><span>{tail}</span></small>
  </span>
}
function Project({ path, remote = false, initial = true }: { path: string; remote?: boolean; initial?: boolean }) {
  const [enabled, set] = useState(initial)
  const name = path.split('/').at(-1)!
  return <button className="property" role="switch" aria-label={remote ? `${enabled ? '移除' : '添加'}项目 ${name}` : name}
    aria-checked={enabled} onClick={() => set(!enabled)}><Folder /><Identity name={name} path={path} />
    {remote ? (enabled ? <Minus /> : <Plus />) : <SwitchTrack />}
  </button>
}

function validAddress(value: string) {
  const match = value.trim().match(/^(\d{1,3}(?:\.\d{1,3}){3}):(\d{1,5})$/)
  return match && match[1].split('.').every(n => +n <= 255) && +match[2] > 0 && +match[2] <= 65535
}

function Share() {
  const [name, setName] = useState('Studio-PC')
  const [address, setAddress] = useState('192.168.1.10:8443')
  const [enabled, enable] = useState(true)
  const [expanded, expand] = useState(true)
  const [code, generate] = useState('00001234')
  const [hidden, hide] = useState(false)
  const [seconds, tick] = useState(300)
  const [password, edit] = useState('')
  const [error, fail] = useState('')
  useEffect(() => {
    if (!enabled || !seconds) return
    const timer = setTimeout(() => tick(seconds - 1), 1000)
    return () => clearTimeout(timer)
  }, [enabled, seconds])
  function toggle() {
    if (!enabled) {
      if (!name.trim()) return fail('请输入设备名。')
      if (!validAddress(address)) return fail('请输入有效的 IPv4 地址和端口')
      regenerate()
    }
    fail(''); edit(''); enable(!enabled)
  }
  function regenerate() {
    generate(String(Math.floor(Math.random() * 100000000)).padStart(8, '0'))
    tick(300); hide(false)
  }
  return <div className="branch">
    <div className="property controller" aria-description={warning}>
      <button className="branch-trigger" aria-expanded={expanded} onClick={() => expand(!expanded)}>
        <MonitorUp />允许局域网设备连接<ChevronRight className="chevron" />
      </button>
      <button role="switch" className="parent-switch" aria-label="允许局域网设备连接" aria-checked={enabled}
        onClick={toggle}><SwitchTrack /></button>
    </div>
    <div className="branches" hidden={!expanded}>
      <div className="dependent-fields">
        {!enabled ? <>
          <label className="property"><Monitor />设备名称<input value={name} onChange={e => setName(e.target.value)} /></label>
          <label className="property"><Globe />本机地址与端口<input value={address} onChange={e => setAddress(e.target.value)} /></label>
          {error && <small role="alert">{error}</small>}
        </> : <>
        <div className="property"><Monitor /><Identity name={name} path={address} /><CopyButton text={address} /></div>
        <div className="property" data-row="pair-code"><Link /><span>一次性配对<small>{seconds ? `请私下分享 · ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}` : '未开启新设备配对。'}</small></span>
          <div className="row-actions">{code && !!seconds && <div className="pair-code"><code>{hidden ? '•••• ••••' : code.slice(0, 4) + ' ' + code.slice(4)}</code>
            <CopyButton text={code} /><IconButton icon={hidden ? Eye : EyeOff} title={hidden ? '显示配对码' : '隐藏配对码'} click={() => hide(!hidden)} /></div>}
            <button className={seconds ? 'action' : 'action primary'} onClick={regenerate}>{seconds ? '重新生成配对码' : '生成配对码'}</button></div>
        </div>
        <div className="property" data-row="password"><Lock /><span>自定义密码{error && <small role="alert">{error}</small>}</span>
          <form className="row-actions" onSubmit={e => {
            e.preventDefault()
            if (!password.trim()) return fail('请输入自定义密码。')
            generate(''); tick(300); edit(''); fail('')
          }}><input type="password" autoComplete="new-password" aria-label="自定义密码（仅模拟）" value={password}
            onChange={e => { edit(e.target.value); fail('') }} />
            <button className="action">设置密码</button></form>
        </div>
        </>}
      </div>
      <div className="project-group"><h3 className="group-heading">共享项目<span>共享对所有已获准的访客生效。隐藏项目不会停止共享。</span></h3>
        {projects.map(path => <Project key={path} path={'D:/MyProjects/Rust/' + path} />)}
      </div>
    </div>
  </div>
}

type Host = { name: string; address: string; online: boolean; remembered: boolean }
const initialHosts: Host[] = [
  { name: 'MacBook Pro', address: '192.168.1.18:8443', online: true, remembered: true },
  { name: 'Studio Desktop', address: '192.168.1.42:8443', online: false, remembered: true },
]
function Device({ name, online, detail, pins, actions, children }: {
  name: string; online: boolean; detail: string; pins: boolean; actions: ReactNode; children?: ReactNode
}) {
  const [open, expand] = useState(true)
  const content = <><Monitor /><span>{name}<small>{detail}</small></span></>
  return <div className="branch">
    <div className="property device-row">
      {children ? <button className="device-name" aria-expanded={open} onClick={() => expand(!open)}><ChevronRight />{content}</button> :
        <div className="device-name"><i />{content}</div>}
      <span className="device-state" data-online={online}>{online ? '已连接' : '离线'}</span>
      <div className="row-actions">{actions}</div>
      {pins && <code>{pin}</code>}
    </div>
    {children && <div className="branches" hidden={!open}><div className="dependent-fields">{children}</div></div>}
  </div>
}

export function Devices({ page, request, navigate, close }: { page: Page; request: boolean; navigate: (page: Page) => void; close: () => void }) {
  const [stage, setStage] = useState<'list' | 'manual' | 'pair'>('list')
  const [address, setAddress] = useState('')
  const [error, fail] = useState('')
  const [remember, setRemember] = useState(false)
  const [refreshing, refresh] = useState(false)
  const [pins, showPins] = useState(false)
  const [hosts, setHosts] = useState(initialHosts)
  const [visitors, setVisitors] = useState(['ThinkPad X1'])
  const [blocked, setBlocked] = useState<string[]>([])
  const dismissRequest = () => navigate('devices')
  const consent = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    if (!refreshing) return
    const timer = setTimeout(() => refresh(false), 750)
    return () => clearTimeout(timer)
  }, [refreshing])
  useEffect(() => {
    if (!request) return
    const frame = requestAnimationFrame(() => consent.current?.showModal())
    return () => cancelAnimationFrame(frame)
  }, [request])
  function go(next: Page) { setStage('list'); fail(''); navigate(next) }
  function pair() {
    if (!validAddress(address)) return fail('请输入有效的 IPv4 地址和端口')
    setAddress(address.trim()); fail(''); setStage('pair')
  }
  const fingerprint = <button className="ghost action" onClick={() => showPins(!pins)}><Eye />{pins ? '隐藏指纹' : '显示指纹'}</button>
  return <>
    <aside><h1>局域网</h1><nav aria-label="局域网">{pages.map(key => {
      const [title, Icon] = sections[key]
      return <div key={key}><button aria-label={title} title={title} aria-current={page === key} onClick={() => go(key)}><Icon />{title}</button></div>
    })}</nav><footer>模拟模式 · 不联网</footer></aside>
    <main className="devices">
      <header><div className="title"><h2>{sections[page][0]}</h2>
        {page === 'connect' && (stage === 'list' ? <>
          <button className="ghost action" aria-label="刷新" onClick={() => refresh(true)}><RefreshCw />{refreshing ? '正在查找…' : '刷新'}</button>
          <button className="ghost action" aria-label="手动输入地址" onClick={() => { setAddress(''); setStage('manual') }}><Plus />手动输入地址</button>
        </> : <button className="ghost action" onClick={() => go('connect')}><ArrowLeft />返回设备列表</button>)}
        {page === 'devices' && fingerprint}
        <button className="close" aria-label="关闭局域网" onClick={close}><X /></button>
      </div></header>
      <section>
        {page === 'connect' && stage === 'list' && <>
          <h3 className="group-heading">局域网中的设备</h3>
          {nearby.map(([name, path]) => <button key={path} className="property" onClick={() => { setAddress(path); setStage('pair') }}>
            <Monitor /><Identity name={name} path={path} /><span className="connect-link">连接<ChevronRight /></span>
          </button>)}
        </>}
        {page === 'connect' && stage === 'manual' && <form onSubmit={e => { e.preventDefault(); pair() }}>
          <h3 className="group-heading">手动输入地址</h3><label className="property"><Globe />主机地址<input autoFocus value={address} placeholder="192.168.1.10:8443" onChange={e => { setAddress(e.target.value); fail('') }} /></label>
          {error && <small role="alert">{error}</small>}<button className="action primary">继续</button>
        </form>}
        {page === 'connect' && stage === 'pair' && <form onSubmit={e => {
          e.preventDefault()
          const name = nearby.find(n => n[1] === address)?.[0] ?? address
          setHosts([{ name, address, online: true, remembered: remember }, ...hosts.filter(h => h.address !== address)])
          go('devices')
        }}><h3 className="group-heading">{address}</h3>
          <label className="property"><Lock />配对码或密码<input required autoFocus type="password" autoComplete="new-password" placeholder="仅输入模拟密码" /></label>
          <button type="button" className="property" aria-description="关闭后仅临时连接。" role="switch" aria-checked={remember} onClick={() => setRemember(!remember)}>
            <MonitorSmartphone />记住此设备<SwitchTrack /></button><button className="action primary">连接</button>
        </form>}
        <div className="share-page" hidden={page !== 'share'}><Share /></div>
        {page === 'devices' && <>
          <h3 className="group-heading">远程主机</h3>
          {hosts.map(host => <Device key={host.address} name={host.name} pins={pins} online={host.online} detail={`${host.address} · ${host.remembered ? '已记住' : '临时'}`}
            actions={<><IconButton icon={host.online ? Unplug : RefreshCw} title={host.online ? '断开连接' : '重新连接'} click={() => setHosts(hosts.map(h => h === host ? { ...h, online: !h.online } : h))} />
              <IconButton icon={Trash} title="忘记设备" click={() => setHosts(hosts.filter(h => h !== host))} /></>}>
            {host.online && <><Project remote path="/Users/alex/Projects/e-agent" /><Project remote initial={false} path="/Users/alex/Projects/ferra-web" /></>}
          </Device>)}
          <h3 className="group-heading">本机访客</h3>
          {visitors.map(name => <Device key={name} name={name} online={name === 'Studio Laptop'} detail={name === 'Studio Laptop' ? '临时' : '已记住'} pins={pins}
            actions={<><IconButton icon={Trash} title="忘记设备" click={() => setVisitors(visitors.filter(v => v !== name))} />
              <IconButton icon={Ban} title="加入黑名单" click={() => { setVisitors(visitors.filter(v => v !== name)); setBlocked([...blocked, name]) }} /></>} />)}
        </>}
        {page === 'blocked' && <><h3 className="group-heading">黑名单中的设备无法访问本机。解除后，对方需要重新配对。</h3>
          {!blocked.length && <div className="empty"><Ban />黑名单为空</div>}
          {blocked.map(name => <div className="property" key={name}><MonitorSmartphone />{name}<button className="action" onClick={() => setBlocked(blocked.filter(v => v !== name))}>解除</button></div>)}
        </>}
      </section>
    </main>
    {request && <dialog className="consent" ref={consent} onCancel={e => { e.stopPropagation(); dismissRequest() }} onClose={e => e.stopPropagation()}>
      <div className="title"><h2>连接请求</h2>{fingerprint}</div>
      <div className="device-name"><MonitorSmartphone /><span>Studio Laptop<small>请求临时连接，仅限本次访问。</small></span></div>
      {pins && <code>{pin}</code>}
      <p>仅允许可信设备。访客能读取共享会话历史，并通过 Agent 在本机执行命令。共享项目不是沙箱。</p>
      <div className="row-actions"><button className="action danger" onClick={() => { setBlocked([...blocked, 'Studio Laptop']); dismissRequest() }}>拒绝并加入黑名单</button>
        <button className="action" onClick={dismissRequest}>忽略</button><button className="action primary" onClick={() => { setVisitors([...visitors, 'Studio Laptop']); dismissRequest() }}>允许</button></div>
    </dialog>}
  </>
}
