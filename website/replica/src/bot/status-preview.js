// Static preview only. The host supplies the website replica's existing React components.
function statusPreview({React, Desktop, samples, Composer, Divider, Agent, Badge, Copy, Markdown, More, Maximize, Restore, PanelRight, Chevron, originalStart}) {
  const h = React.createElement
  const bot = 'workspace-bot'
  const cwd = samples['zh-CN'][0].cwd
  const route = (backend, model) => ({backend, model: {model, reasoning_effort: 'high'}})
  const targets = [
    ['layout','窄窗口布局回归','codex','GPT-5.5','Working','派发',3,'检查 1024 和 1280 两档窗口的布局。','1280 下的侧栏和输入框正常。我正在逐档缩窄窗口，检查长文件名会不会挤掉操作按钮。'],
    ['export','导出耗时分析','pi','DeepSeek V4','Working','接管',1510,'接着昨天的记录，复测批量导出。','单次导出的耗时已经稳定。正在对比 100 份与 500 份报告的批处理结果。'],
    ['sign','Windows 安装包签名','claude','Opus 4.7','Blocked','派发',1550,'检查安装包是否可以签名。','安装包和校验清单已就绪。需要你批准使用发布证书，才能继续签名。'],
    ['report','整理发布检查清单','codex','GPT-5.5','Unread','派发',8,'整理这次候选版的发布条件。','已整理 18 项检查，15 项通过。窄窗口、导出性能和安装包签名还没有结论。'],
    ['linux','Linux 字体回退','pi','Gemini 3.1 Pro','Idle','接管',47,'确认中英文混排时的字体回退。','三种缩放比例下的标点、数字和行距都正常。'],
    ['old','历史基线','codex','GPT-5.5','Idle','派发',1440,'归档基线。','已归档。']
  ].map(([id,title,agent,model,status,source,age,User,text]) => ({id,title,route:route(agent,model),status,source,age,cwd,items:[{User},{Tool:{label:'read release/checks.md', detail:`# ${title}\n\n${User}\n\n${text}`}},{Answer:{text}}]}))
  const events = [targets[0],targets[3],...targets]
  const delivered = [
    ['release/发布检查清单.md','4.8 KB','## 发布检查清单\n\n**15 / 18** 项通过\n\n- 窄窗口布局：回归中\n- 批量导出：复测中\n- Windows 签名：待审批\n\n### 已通过\n\n启动、升级、卸载、主题、字体回退、快捷键、历史恢复及基础导出均正常。'],
    ['bench/export-baseline.csv','18 KB','```csv\ncount,p50_ms,p95_ms\n1,82,105\n10,640,815\n100,6240,8570\n500,31040,41900\n```'],
    ['release/overview.png','86 KB'],
    ['release/候选版说明.pdf','242 KB','## 候选版说明\n\n修复了中英文混排的字体回退，并优化了报告导出的峰值内存。'],
    ['qa/回归结果.xlsx','32 KB','| 窗口 | 结论 |\n|---|---|\n| 1440 | 通过 |\n| 1280 | 通过 |\n| 1024 | 复测中 |'],
    ['release/发布检查清单.md','3 KB','初稿'],
    ['windows/checksums.txt','1.2 KB','Windows x64 · 校验结果\n\n- installer.exe   OK\n- portable.zip   OK'],
    ['bench/metrics.json','6.4 KB','```json\n{ "samples": 120, "p95_ms": 105 }\n```'],
    ['qa/desktop-traces.zip','2.6 MB','### 归档内容\n\n- startup.log\n- desktop.log\n- export.json'],
    ['windows/sign.ps1','2.1 KB','```powershell\nGet-AuthenticodeSignature .\\installer.exe\n```'],
    ['linux/font-fallback.log','11 KB','```text\n[OK] Inter\n[OK] Noto Sans CJK SC\n[OK] JetBrains Mono\n```'],
    ['archive/回归结果.xlsx','28 KB','### 上一版回归结果\n\n共 16 项，全部通过。'],
    ['archive/notes.txt','1 KB','旧记录']
  ]
  const files = delivered.filter(([path],i) => !/\.(png|webp|jpe?g|gif|svg|bmp|avif)$/i.test(path) && delivered.findIndex(([p])=>p===path)===i).slice(0,10)
  const seed = {id:bot,cwd,title:'花火 Bot',route:route('codex','GPT-5.5'),status:'Idle',items:[]}
  for(const rows of Object.values(samples)) rows.unshift(seed,...targets)
  function start(options) {
    const state = originalStart(options)
    for(const row of state.rows) {
      if(row.id===bot) Object.assign(row,{preview:0,fraction:.37})
      const target = targets.find(t=>t.id===row.id)
      if(target) Object.assign(row,{settled:true,started:Date.now()-target.age*60000})
    }
    return {...state,active:bot,tabs:[bot,...state.rows.slice(targets.length+1,targets.length+3).map(r=>r.id)]}
  }
  function Face(){return h('svg',{className:'bloom-icon',viewBox:'0 0 128 128'},h('path',{d:'__BLOOM__',fill:'#ffbc96'}),h('path',{stroke:'#33252c',strokeWidth:6,strokeLinecap:'round',fill:'none',d:'M49 53v9M79 53v9M56 74q8 8 16 0'}))}
  function Row({open,selected}){return h('div',{className:'session bot-row'+(selected?' selected':'')},h('button',{onClick:open},h(Face),h('strong',null,seed.title),h('small',null,'🛠️',h('span',{className:'bot-working'},h('i'),h('i'),h('i')))))}
  function Bot(props) {
    const {row,change,open,rows,full,setFull,scrolls}=props
    const body=React.useRef(null), transcript=React.useRef(null)
    const [width,resize]=React.useState(0)
    React.useLayoutEffect(()=>{
      const observer=new ResizeObserver(()=>resize(body.current.clientWidth))
      observer.observe(body.current)
      if(body.current.clientWidth<520&&!row.hidden) setFull(true)
      transcript.current.scrollTop=scrolls.get(bot)||0
      return ()=>observer.disconnect()
    },[])
    const narrow=width<520, expanded=full&&!row.hidden
    const panel=expanded?width:row.hidden||narrow?0:Math.min(width-300,Math.max(218,width*row.fraction))
    const toggle=()=>{change({hidden:!!panel});setFull(narrow&&!panel)}
    const preview=i=>{change({file:i,showFile:true,hidden:false});setFull(narrow||expanded)}
    const selected=files[row.file||0]
    const status={Working:'工作中',Blocked:'待审批',Unread:'已完成',Idle:'空闲'}
    const sessions=[...new Map(events.map(t=>[t.id,t])).values()].map(t=>{
      const current=rows.find(r=>r.id===t.id)
      return {...t,...current,age:current.stopped||current.turns.length?0:t.age}
    })
      .filter(t=>['Working','Blocked'].includes(t.status)||t.age<1440)
      .sort((a,b)=>{const rank=t=>t.status==='Working'?0:t.status==='Blocked'?1:2;return rank(a)-rank(b)||a.age-b.age})
    function session(t){
      const age=t.age>=60?`${Math.floor(t.age/60)}h`:`${t.age}m`
      return h('button',{className:'target-row',key:t.id,onClick:()=>open(t.id),title:`${t.source} · ${t.title} · ${status[t.status]} ${age} · ${t.cwd}`},
        h(Agent,{agent:t.agent}), h('span',{className:'item-text'},h('strong',null,t.title),h('small',null,`${t.model} · ${t.effort}  /  ${t.source}`)),
        h('span',{className:'item-state'},h(Badge,{row:t}),h('small',{className:t.status},t.status==='Blocked'?'待审批':t.age?age:'刚刚')))
    }
    function file([path,size],i,inline=false){
      const [dir,name]=path.split('/'),ext=name.split('.').pop().toUpperCase()
      const attrs={key:path,title:path,onClick:()=>preview(i)}
      if(inline) return h('div',{className:'bot-document',key:path},h('button',{...attrs,className:'bot-document-open'},h('span',{className:'bot-paper'},ext),h('span',{className:'bot-document-info'},h('strong',null,name),h('small',null,size))))
      const archive=/^(zip|7z|rar|tar|tgz|gz|bz2|xz|zst|cab)$/i.test(ext)
      return h('button',{...attrs,className:'file-row'},h('span',{className:'sheet-icon '+(archive?'archive':'paper'),style:{'--letters':ext.length},'aria-hidden':true},ext),h('span',{className:'item-text'},h('strong',null,name),h('small',null,dir+'/')),h('small',null,size))
    }
    function group(name,items){
      const folded=row[name]
      return h('section',null,h('button',{className:'group-title','aria-expanded':!folded,onClick:()=>change({[name]:!folded})},h(Chevron),name,h('small',null,items.length)),!folded&&items)
    }
    const [menu,setMenu]=React.useState(false)
    const active=row.showFile?'Preview':'Status'
    const compact=panel<220
    const tabs=['Preview','Status'].map(name=>h('button',{key:name,'aria-pressed':active===name,onClick:()=>{
      setMenu(false)
      change({showFile:name==='Preview'})
    }},name))
    const navigation=h('nav',{className:'panel-tabs','aria-label':'会话面板',onBlur:e=>{
      if(!e.currentTarget.contains(e.relatedTarget)) setMenu(false)
    },onKeyDown:e=>{if(menu&&e.key==='Escape'){setMenu(false);e.stopPropagation()}}},
      !compact&&tabs,
      h('span',{className:'grow'}),
      h('button',{className:compact?'compact-picker':'icon',title:'会话面板列表','aria-expanded':menu,onClick:()=>setMenu(!menu)},compact&&active,h(More)),
      menu&&h('div',{className:'panel-list'},tabs),
      !compact&&!narrow&&h('button',{className:'icon',title:expanded?'还原面板':'最大化面板',onClick:()=>{setMenu(false);setFull(!expanded)}},h(expanded?Restore:Maximize)),
      h('button',{className:'icon',title:'折叠侧栏',onClick:()=>{setMenu(false);toggle()}},h(PanelRight)))
    const bubble=text=>h('div',{className:'bubble'},text)
    const answer=(text,time,...docs)=>h('div',{className:'reply'},h(Markdown,{text}),docs.length>0&&h('div',{className:'bot-documents'},docs.map(i=>file(files[i],i,true))),h('div',{className:'meta'},h(Copy,{text}),h('time',null,time)))
    return h('div',{className:'body bot-chat',ref:body},
      h('div',{className:'pane',style:expanded?{display:'none'}:{}},
        h('div',{className:'bot-banner'},h(Face),seed.title),
        h('div',{className:'transcript',ref:transcript,onScroll:e=>scrolls.set(bot,e.currentTarget.scrollTop)},h('div',{className:'flow'},
          bubble('接着昨天的导出分析，帮我看看这个候选版能不能发。'),
          answer('我接手了导出分析，也安排了窄窗口回归。上次的基线里，导出 100 份报告的 P95 是 **8.57 秒**。这次会用同一批数据复测。','14:08',1),
          bubble('先把已经确认的项目整理给我。签名等我审批，不要发布。'),
          answer('**18 项检查已通过 15 项**，还差这三项：\n\n- 窄窗口：1280 下正常，正在检查 1024 下的长文件名。\n- 批量导出：复测 100 份和 500 份报告。\n- Windows 签名：等你审批，暂不使用发布证书。\n\n清单已更新。两项回归跑完后，我再把结果补进去。','14:17',0),
          row.turns.map((turn,i)=>h(React.Fragment,{key:i},bubble(turn.input),turn.completed?answer('收到，我会把这条要求记在本次发布检查里。',turn.completed):h('div',{className:'responding'},'🤔 …'))),h(Composer,props)))),
      !expanded&&h(Divider,{name:'调整侧栏宽度',collapsed:!panel,onToggle:toggle,onDelta:dx=>{if(!narrow)change({hidden:panel-dx<160,fraction:Math.min(width-300,panel-dx)/width})}}),
      panel>0&&h('section',{className:'preview bot-panel',style:{width:panel}},
        h('div',{className:'status-scroll',hidden:!!row.showFile},group('Sessions',sessions.map(session)),group('Attachments',files.map((f,i)=>file(f,i)))),
        h('div',{className:'file-panel',hidden:!row.showFile},
          h('div',{className:'preview-head'},h('span',{title:selected[0]},selected[0]),h(Copy,{text:selected[2]})),
          h('div',{className:'snapshot file-content',key:selected[0]},h(Markdown,{text:selected[2]}))),
        navigation))
  }
  function App(){
    const [theme,onThemeChange]=React.useState('ferra'),[language,onLanguageChange]=React.useState('zh-CN'),[maskPreviews,onMaskChange]=React.useState(true)
    return h(Desktop,{theme,onThemeChange,language,onLanguageChange,maskPreviews,onMaskChange})
  }
  return {App,Bot,Row,Face,start}
}
