import { useState, type FormEvent } from 'react'
import {
  ArrowLeft, Asterisk, ChevronRight, CircleCheck, Ellipsis, Folder, FolderOpen,
  Globe, Info, Link, Minus, Monitor, MonitorUp, Plus, RefreshCw, Trash, Unplug,
} from 'lucide-react'
import mark from '../../../../crates/e-mobile/assets/mark.svg'
import { Popover } from './Popover'

export type Host = { name: string; address: string; online: boolean; remembered: boolean; project: string; mounted: boolean }
export const sampleHost: Host = {
  name: 'MacBook Pro', address: '192.168.1.10:8443', online: true, remembered: true, project: 'e-agent', mounted: true,
}

function PageTitle({ title }: { title: string }) {
  return <div className="page-title row"><img width={22} src={mark} alt="" />{title}</div>
}

const help = [
  [Globe, 'Use the same network', 'Connect both devices to the same trusted local network.'],
  [MonitorUp, 'Enable sharing', 'In e Desktop, open Devices and choose Share this PC. Review the projects before you start sharing.'],
  [Link, 'Enter the invitation', 'Choose a LAN device or enter its address and port. Check the address, then enter the code or password shown on the computer.'],
  [CircleCheck, 'Approve the request', 'Tap Pair and approve this device on the computer. Then choose a project to mount.'],
] as const

export function Connect({ adding, back, pair }: { adding: boolean; back: () => void; pair: (host: Host) => void }) {
  const [showHelp, setHelp] = useState(false)
  const [remember, setRemember] = useState(false)
  const [error, setError] = useState('')
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = event.currentTarget
    const address = form.querySelector('input')!.value.trim()
    const [ip, port] = address.split(':')
    if (!/^(\d{1,3}\.){3}\d{1,3}:\d{1,5}$/.test(address) || ip.split('.').some(n => +n > 255) || +port > 65535)
      return setError('Enter the LAN IPv4 address and port, e.g. 192.168.1.10:8443')
    if (!form.querySelector<HTMLInputElement>('input[type=password]')!.value) return setError("Enter the host's code or password.")
    form.reset()
    pair({ ...sampleHost, address, name: 'Mobile QA Host', project: 'Synthetic Project', mounted: false, remembered: remember })
  }
  return <section className="connect stack">
    <div className="pair-bar row">
      {showHelp || adding ? <button onClick={showHelp ? () => setHelp(false) : back}><ArrowLeft size={18} />Back</button> : <PageTitle title="Connect to a host" />}
      {!showHelp && <button onClick={() => setHelp(true)}><Info size={17} />Help</button>}
    </div>
    <div className="scroll stack">
      {showHelp && <div className="help stack">
        <div className="rule">Connect to a host</div>
        {help.map(([Icon, title, text]) => <div className="row" key={title}><Icon size={19} /><div><strong>{title}</strong><p>{text}</p></div></div>)}
      </div>}
      <form hidden={showHelp} className="stack" onSubmit={submit} autoComplete="off" onInput={() => setError('')}>
        <div className="rule">{adding ? 'Connect to a host' : 'Local network'}</div>
        <label>Host address<div className="field row"><Monitor size={17} /><input aria-label="Host address" placeholder="192.168.1.10:8443" /></div></label>
        <label>Pairing code or password<div className="field row"><Asterisk size={17} /><input aria-label="Pairing code or password" type="password" autoComplete="new-password" placeholder="Code or password" /></div></label>
        <div>
          <button type="button" role="switch" aria-checked={remember} onClick={() => setRemember(!remember)}>Remember this host<span /></button>
          <p>{remember ? 'Reconnect without a new code if the host allows it.' : 'Temporary access. Pair again after disconnecting.'}</p>
        </div>
        <div className="stack pair-action">
          {error && <small className="error">{error}</small>}
          <button type="submit" className="primary"><Link size={17} />Pair</button>
        </div>
      </form>
    </div>
  </section>
}

export function Devices({ hosts, update, open, add }: {
  hosts: Host[]; update: (hosts: Host[]) => void; open: (host: Host) => void; add: () => void
}) {
  const [details, setDetails] = useState<{ host: Host; anchor: HTMLElement }>()
  const [folded, setFolded] = useState<string[]>([])
  function change(host: Host, patch: Partial<Host> | null) {
    update(hosts.flatMap(h => h !== host ? h : patch ? { ...host, ...patch } : []))
    setDetails(undefined)
  }
  return <section className="devices stack">
    <div className="scroll stack">
      {hosts.map(host => {
        const { online, mounted, address } = host
        const closed = folded.includes(address)
        return <div className="host" key={host.address}>
          <div className="host-row row">
            <button className="host-name grow" aria-expanded={!closed} onClick={() => setFolded(closed ? folded.filter(a => a !== address) : [...folded, address])}>
              <ChevronRight size={16} className="accent" /><Monitor size={17} />
              <strong className="grow truncate">{host.name}</strong><span className={online ? 'online' : ''}>{online ? 'Online' : 'Offline'}</span>
            </button>
            {!online && <button className="icon-action" aria-label="Reconnect" onClick={() => change(host, { online: true })}><RefreshCw size={18} /></button>}
            <button className="icon-action" aria-label="Host details" aria-haspopup="dialog" aria-expanded={details?.host === host}
              onClick={e => setDetails({ host, anchor: e.currentTarget })}><Ellipsis size={18} /></button>
          </div>
          {!closed && (online || mounted) && <div className="project row">
            <button className="grow" disabled={!mounted || !online} onClick={() => open(host)}>
              {mounted && online ? <FolderOpen size={17} className="accent" /> : <Folder size={17} />}
              <span className="grow truncate">{host.project}</span>
              {mounted && online && <ChevronRight size={16} />}
            </button>
            {!mounted && <button className="icon-action accent" aria-label="Mount project" onClick={() => change(host, { mounted: true })}><Plus size={18} /></button>}
          </div>}
        </div>
      })}
    </div>
    <div className="row device-footer"><PageTitle title="Devices" /><button onClick={add}><Plus size={18} />Add host</button></div>
    {details && <Popover anchor={details.anchor} label="Host details" close={() => setDetails(undefined)}>
      <HostDetails host={details.host} change={patch => change(details.host, patch)} />
    </Popover>}
  </section>
}

function HostDetails({ host, change }: { host: Host; change: (patch: Partial<Host> | null) => void }) {
  return <div className="host-details stack">
    <div className="stack"><strong>{host.name}</strong><small>{host.address} · {host.remembered ? 'Remembered' : 'Temporary'}</small></div>
    {host.mounted && <button aria-label={`Remove project ${host.project}`} onClick={() => change({ mounted: false })}>
      <Minus size={17} /><span className="truncate">Remove {host.project}</span>
    </button>}
    {host.online ? <button onClick={() => change(host.remembered ? { online: false } : null)}><Unplug size={17} />Disconnect</button> :
      <button className="error" onClick={() => change(null)}><Trash size={17} />Forget host</button>}
  </div>
}
