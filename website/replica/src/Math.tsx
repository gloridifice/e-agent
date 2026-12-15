import katex from 'katex'
import 'katex/dist/katex.min.css'

export default function MathText({ text, displayMode = false }: { text: string; displayMode?: boolean }) {
  const html = katex.renderToString(text, { displayMode, throwOnError: false, trust: false })
  return <span dangerouslySetInnerHTML={{ __html: html }} />
}
