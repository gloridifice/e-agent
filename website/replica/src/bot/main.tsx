import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import type { Theme } from '../theme'
import { BotWorkspace } from './BotWorkspace'
import '../site-workspace.css'

function BotPreview() {
  const [theme, setTheme] = useState<Theme>('ferra')
  const [mask, setMask] = useState(true)
  return <BotWorkspace theme={theme} onThemeChange={setTheme} language="zh-CN" maskPreviews={mask} onMaskChange={setMask} />
}

createRoot(document.getElementById('root')!).render(<BotPreview />)
