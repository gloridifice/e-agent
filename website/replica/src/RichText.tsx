import { lazy, memo, Suspense, createContext, useContext } from 'react'
import Markdown, { type Components } from 'react-markdown'
import remarkGfm from 'remark-gfm'
import remarkMath from 'remark-math'
import hljs from 'highlight.js/lib/core'
import rust from 'highlight.js/lib/languages/rust'
import shell from 'highlight.js/lib/languages/bash'
import json from 'highlight.js/lib/languages/json'
import { CopyButton } from './controls'
import Chart from './Chart'
import * as themes from 'desktop:themes'
import './rich.css'

hljs.registerLanguage('rust', rust)
hljs.registerLanguage('bash', shell)
hljs.registerLanguage('json', json)
const MathText = lazy(() => import('./Math'))
export const Palette = createContext<keyof typeof themes>('ferra')

function Highlight({ text, language }: { text: string; language: string }) {
  if (!hljs.getLanguage(language)) return <>{text}</>
  return <span dangerouslySetInnerHTML={{ __html: hljs.highlight(text, { language }).value }} />
}
export const Source = memo(function Source({ text, language }: { text: string; language: string }) {
  if (!text.startsWith('diff --git'))
    return (
      <pre>
        <Highlight text={text} language={language} />
      </pre>
    )
  let old = 0,
    next = 0
  return (
    <div className="diff">
      {text.split('\n').map((line, i) => {
        const hunk = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/)
        if (hunk) {
          old = Number(hunk[1])
          next = Number(hunk[2])
          return null
        }
        if ((!next && !old) || !/^[-+ ]/.test(line)) return null
        const mark = line[0],
          number = mark === '-' ? old : next
        if (mark !== '-') next++
        if (mark !== '+') old++
        return (
          <div key={i} className={mark === '+' ? 'added' : mark === '-' ? 'removed' : ''}>
            <span>{number}</span>
            <span>{mark}</span>
            <code>
              <Highlight text={line.slice(1)} language={language} />
            </code>
          </div>
        )
      })}
    </div>
  )
})
export const Answer = memo(function Answer({ text, image }: { text: string; image?: Components['img'] }) {
  const theme = useContext(Palette)
  return (
    <div className="markdown">
      <Markdown
        remarkPlugins={[remarkGfm, remarkMath]}
        skipHtml
        disallowedElements={image ? undefined : ['img']}
        components={{
          img: image,
          pre: ({ node, children }) => {
            const code = node?.children[0]
            if (code?.type !== 'element') return <pre>{children}</pre>
            const body = code.children[0]
            const source = body?.type === 'text' ? body.value.replace(/\n$/, '') : ''
            const language = String(code.properties.className ?? '').match(/language-([\w-]+)/)?.[1] ?? 'text'
            const diagram = language === 'mermaid' ? themes[theme].diagrams[source] : null
            return (
              <div className="block">
                <CopyButton text={source} />
                <Suspense fallback={<pre>{source}</pre>}>
                  {language === 'echart' ? (
                    <Chart text={source} />
                  ) : diagram ? (
                    <img className="diagram" alt={source} src={diagram} />
                  ) : language === 'math' ? (
                    <MathText text={source} displayMode />
                  ) : (
                    <div className="code">
                      <small>{language}</small>
                      <pre>
                        <Highlight text={source} language={language} />
                      </pre>
                    </div>
                  )}
                </Suspense>
              </div>
            )
          },
          code: ({ className, children }) =>
            className?.includes('math-inline') ? (
              <Suspense fallback={children}>
                <MathText text={String(children)} />
              </Suspense>
            ) : (
              <code>{children}</code>
            ),
          table: ({ node, children }) => (
            <div className="block">
              <CopyButton text={text.slice(node?.position?.start.offset, node?.position?.end.offset)} />
              <table>{children}</table>
            </div>
          ),
        }}
      >
        {text}
      </Markdown>
    </div>
  )
})
