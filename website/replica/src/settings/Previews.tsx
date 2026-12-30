import { useState, type CSSProperties, type ReactNode } from 'react'
import { FileCode2, ListTree, MessagesSquare } from 'lucide-react'
import { Activities, CallRow, groups, type Call } from '../Activity'
import { ActivityView, type ActivityProps } from '../Conversation'
import { activityIcons, CompactActivities, Layout } from '../compact/CompactActivities'
import { classify } from '../compact/summary'
import { Source } from '../RichText'
import { fixtures } from '../simulation'
import type { defaults } from './catalog'
import '../compact/compact.css'
import './previews.css'

type Values = typeof defaults

function exampleRows(zh: boolean) {
  const session = fixtures[zh ? 'zh-CN' : 'en'].find(row => row.id === 'search')!
  const tools = session.items!.flatMap(item => 'Tool' in item ? [item.Tool] : [])
  const tests = ['search', 'project_path'].map((name, i) => ({
    label: `${zh ? '运行' : 'Run'} cargo test session::${name}`,
    detail: '',
    timing: { Finished: 600 + i * 200 },
  }))
  const calls = tools.flatMap((tool, i) => {
    const test = /^(运行|Run) /i.test(tool.label)
    const timing = { Finished: test ? 1300 : 190 + i * 40 }
    return [...(test ? tests : []), { ...tool, timing }]
  })
  return groups(calls.map(Tool => ({ Tool })))
    .flatMap(group => 'rows' in group ? group.rows : [])
}

function iconFor(call: Call) {
  return activityIcons[classify(call)]
}

function IconActivities(props: ActivityProps) {
  return <Activities {...props} iconFor={iconFor} />
}

export function WorkspacePreview({ values, reduced, children }: { values: Values; reduced: boolean; children: ReactNode }) {
  const view = values.mode !== '标准' ? CompactActivities : values.icons ? IconActivities : Activities
  const regular = sampleFont(values, 'regular')
  const mono = sampleFont(values, 'mono')
  const style = {
    '--regular-family': regular.fontFamily, '--mono-family': mono.fontFamily,
    '--body-size': `${values.regularSize}px`, '--mono-size': `${values.monoSize}px`,
    '--global-scale': Number(values.zoom) / 100, '--chat-scale': Number(values.chatZoom) / 100,
    '--preview-scale': Number(values.previewZoom) / 100, '--code-scale': Number(values.codeZoom) / 100,
  } as CSSProperties
  return <div className="settings-workspace" style={style} data-align={values.align} data-static={reduced}>
    <Layout.Provider value={{ mode: 'track', zh: values.language !== 'English' }}>
      <ActivityView.Provider value={view}>{children}</ActivityView.Provider>
    </Layout.Provider>
  </div>
}

const samples = { zh: exampleRows(true), en: exampleRows(false) }
export function ActivityPreview({ values, zh = true }: { values: Values; zh?: boolean }) {
  const rows = zh ? samples.zh : samples.en
  const [selected, pick] = useState(-1)
  return (
    <div className="e-replica live-sample activity-sample" role="group" aria-label={zh ? '条目显示预览' : 'Activity preview'}>
      <div className="sample-pane">
        <div className="sample-caption"><ListTree />{zh ? '操作记录' : 'Activity'}</div>
        <div className="transcript">
          {values.mode === '标准' ? (
            <div className="activities">
              {rows.map(row => <CallRow key={row[0].index} row={row} selected={selected} pick={pick}
                icon={values.icons ? iconFor(row[0]) : undefined} />)}
            </div>
          ) : (
            <CompactActivities rows={rows} closed selected={selected} pick={pick} started={0} previewOpen zoom={() => {}} />
          )}
        </div>
      </div>
    </div>
  )
}

export function sampleFont(values: Values, key: 'regular' | 'mono', pane = 100, code = false): CSSProperties {
  function family(name: string) {
    return name === 'Inter' ? 'eInter' : name === 'JetBrains Mono' ? 'eMono' : JSON.stringify(name)
  }
  const fallback = String(values[key + 'Fallback'])
  const families = [family(String(values[key]))]
  if (fallback !== '系统默认') families.push(family(fallback))
  families.push('"Microsoft YaHei UI"', key === 'mono' ? 'monospace' : 'sans-serif')
  const scale = Number(values.zoom) / 100 * pane / 100 * (code ? Number(values.codeZoom) / 100 : 1)
  return { fontFamily: families.join(', '), fontSize: Number(values[key + 'Size']) * scale }
}

export function TypographyPreview({ values }: { values: Values }) {
  const chat = Number(values.chatZoom)
  const preview = Number(values.previewZoom)
  return (
    <figure className="e-replica live-sample type-sample" aria-label="字体与缩放预览">
      <div className="sample-pane">
        <div className="sample-caption"><MessagesSquare />会话</div>
        <div className="sample-chat" style={sampleFont(values, 'regular', chat)}>
          <div className="sample-prose">
            <div className="bubble">搜 Rust 也能找到 rust 吗？</div>
            <div>可以。先把关键词转成小写：</div>
          </div>
          <div className="sample-code" style={sampleFont(values, 'mono', chat, true)}>
            <Source text="let term = query.to_lowercase();" language="rust" />
          </div>
        </div>
      </div>
      <div className="sample-pane">
        <div className="sample-caption"><FileCode2 />预览 · search.rs</div>
        <div className="sample-output" style={sampleFont(values, 'mono', preview)}>
          <Source text={'fn matches(title: &str, term: &str) -> bool {\n    title.to_lowercase().contains(term)\n}'} language="rust" />
        </div>
      </div>
    </figure>
  )
}
