import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { BookOpen, Check, Plus, SlidersHorizontal, Trash2, X } from 'lucide-react'
import { AgentIcon, useText } from '../controls'
import { bloomShapes, Character, type Appearance } from './avatars/Character'
import { useReaction, type Mood } from './avatars/motion'
import { colors, ink } from './colors'
import { agentNames, type Route } from './demo'

export function AvatarButton({ appearance, mood, title, open }: {
  appearance: Appearance; mood: Mood; title: string; open: (button: HTMLElement) => void
}) {
  const zh = useText().language === 'zh-CN'
  const [pose, poke] = useReaction(mood)
  return (
    <button className="avatar-button" title={zh ? `更换 ${title} 的头像` : `Change ${title} avatar`} onClick={(event) => {
      poke()
      open(event.currentTarget)
    }}>
      <i className="bot-face"><Character {...appearance} pose={pose} live /></i>
    </button>
  )
}

export function AvatarPicker({ appearance, select }: { appearance: Appearance; select: (value: Appearance) => void }) {
  const zh = useText().language === 'zh-CN'
  const names = { 花火原版: 'Bloom', 圆瓣: 'Petals', 四叶: 'Clover', 涟漪: 'Ripple', 星芒: 'Star', 强调色: 'Peach', 玫瑰: 'Rose', 成功: 'Green', 提示: 'Yellow', 错误: 'Red', 链接: 'Blue', 雾色: 'Mist', 正文: 'Text' }
  return (
    <div className="bot-picker">
      <div className="bot-shapes" role="group" aria-label={zh ? '头像造型' : 'Shape'}>
        {bloomShapes.map((shape) => (
          <button key={shape} type="button" aria-pressed={shape === appearance.shape}
            onClick={() => select({ ...appearance, shape })}>
            <Character shape={shape} color={appearance.color} />{zh ? shape : names[shape]}
          </button>
        ))}
      </div>
      <div className="bot-colors" role="group" aria-label={zh ? '头像颜色' : 'Color'}>
        {Object.entries(colors).map(([name, color]) => (
          <button key={color} type="button" title={zh ? name : names[name as keyof typeof colors]} aria-pressed={color === appearance.color}
            onClick={() => select({ ...appearance, color })}>
            <i style={{ background: color }}>{color === appearance.color && <Check color={ink} />}</i>
          </button>
        ))}
      </div>
    </div>
  )
}

function Sheet({ title, description, children, close, save }: {
  title: string
  description: string
  children: ReactNode
  close: () => void
  save: () => void
}) {
  const t = useText()
  const zh = t.language === 'zh-CN'
  const ref = useRef<HTMLDialogElement>(null)
  useLayoutEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return (
    <dialog
      className="bot-sheet"
      aria-label={title}
      ref={ref}
      onCancel={close}
      onClick={(e) => { if (e.target === e.currentTarget) close() }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <form onSubmit={(e) => { e.preventDefault(); save(); close() }}>
        <div className="sheet-title">
          <strong>{title}</strong>
          <button type="button" className="icon" title={t('close')} onClick={close}><X /></button>
        </div>
        <p>{description}</p>
        <div className="sheet-content">{children}</div>
        <div className="sheet-buttons">
          <button type="button" onClick={close}>{zh ? '取消' : 'Cancel'}</button>
          <button type="submit">{zh ? '保存' : 'Save'}</button>
        </div>
      </form>
    </dialog>
  )
}

export function Profile({ title, appearance, save, close, memory, models }: {
  memory: () => void
  models: () => void
  title: string
  appearance: Appearance
  save: (name: string, appearance: Appearance) => void
  close: () => void
}) {
  const zh = useText().language === 'zh-CN'
  const [name, rename] = useState(title)
  const [look, pick] = useState(appearance)
  return (
    <Sheet title={zh ? 'Bot 资料' : 'Bot profile'} description={zh ? '名称和头像会同步到这个项目的所有工作树。' : 'All worktrees in this project share the name and avatar.'} close={close}
      save={() => save(name.trim() || title, look)}>
      <div className="bot-profile">
        <i className="bot-face"><Character {...look} /></i>
        <input aria-label={zh ? 'Bot 名称' : 'Bot name'} value={name} maxLength={30} onChange={(e) => rename(e.target.value)} />
        <AvatarPicker appearance={look} select={pick} />
        <div className="bot-tools">
          <button type="button" onClick={memory}><BookOpen />{zh ? '记忆' : 'Memory'}</button>
          <button type="button" onClick={models}><SlidersHorizontal />{zh ? '委派模型' : 'Assignment models'}</button>
        </div>
      </div>
    </Sheet>
  )
}

export function ModelSettings({ routes, save, close }: {
  routes: Route[]
  save: (value: Route[]) => void
  close: () => void
}) {
  const zh = useText().language === 'zh-CN'
  const [draft, set] = useState(routes)
  const change = (i: number, patch: Partial<Route>) => set(draft.map((r, n) => i === n ? { ...r, ...patch } : r))
  return (
    <Sheet
      title={zh ? 'Bot 委派模型' : 'Assignment models'}
      description={zh ? '所有项目共用。Bot 根据备注从已启用的模型中选择，不影响聊天模型。' : 'Bots in all projects use your notes to choose an enabled model. This does not change the chat model.'}
      close={close}
      save={() => save(draft)}
    >
      {draft.map(({ agent, model, enabled, note }, i) => (
        <div className="bot-route" key={agent + model}>
          <button
            type="button" role="switch" aria-checked={enabled}
            onClick={() => change(i, { enabled: !enabled })}
          >
            <AgentIcon agent={agent} /> {agentNames[agent]} <span>{model}</span>
            <i className="route-toggle" />
          </button>
          <input aria-label={`${model} ${zh ? '备注' : 'Notes'}`} placeholder={zh ? '备注，例如：适合排查复杂问题' : 'When to use this model'} value={note}
            onChange={(e) => change(i, { note: e.target.value })} />
        </div>
      ))}
      {!draft.some((r) => r.enabled) && <p className="error">{zh ? '全部关闭后，Bot 将无法派发任务。' : 'Enable a model to assign tasks.'}</p>}
    </Sheet>
  )
}

export function Memory({ title, memory, save, close }: {
  title: string
  memory: string[]
  save: (value: string[]) => void
  close: () => void
}) {
  const zh = useText().language === 'zh-CN'
  const [draft, set] = useState(memory)
  return (
    <Sheet title={zh ? `${title} 的记忆` : `${title} · Memory`} description={zh ? '同一仓库的工作树共享这些记忆。忘记一条记忆不会删除聊天记录。' : 'Worktrees share these memories. Removing one keeps your chat history.'}
      close={close} save={() => save(draft.map((s) => s.trim()).filter(Boolean))}>
      {draft.map((fact, i) => (
        <div className="bot-fact" key={i}>
          <input aria-label={`${zh ? '记忆' : 'Memory'} ${i + 1}`} placeholder={zh ? '要记住的偏好或项目约定' : 'Preference or project convention'} value={fact}
            onChange={(e) => set(draft.with(i, e.target.value))} />
          <button className="icon" title={zh ? '忘记' : 'Forget'} type="button" onClick={() => set(draft.filter((_, n) => n !== i))}>
            <Trash2 />
          </button>
        </div>
      ))}
      <button className="add-fact" type="button" onClick={() => set([...draft, ''])}><Plus /> {zh ? '添加记忆' : 'Add memory'}</button>
    </Sheet>
  )
}
