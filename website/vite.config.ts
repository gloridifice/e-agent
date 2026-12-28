import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import react from '@vitejs/plugin-react'
import { parse } from 'smol-toml'
import { defineConfig } from 'vite'
import { renderMermaidSVG } from 'beautiful-mermaid'
import type { Fixture } from './replica/src/simulation'
import { botFiles } from './replica/bot-files'

const desktop = resolve(import.meta.dirname, '../crates/e-desktop')
const assets = resolve(import.meta.dirname, '../crates/e-native-ui/assets')
const gallery = resolve(desktop, 'assets/gallery')
const logo = resolve(import.meta.dirname, '../readme/logo.png')
const fixtures = [resolve(desktop, 'src/demo.json'), resolve(import.meta.dirname, '../tools/record-desktop/demo.en.json')]

// Only bundled answers can contain diagrams. Keep the layout engine out of the browser.
function diagrams(rows: Fixture[], c: Record<string, string>) {
  const result: Record<string, string> = {}
  for (const row of rows)
    for (const item of row.items ?? []) {
      if (!('Answer' in item)) continue
      const text = typeof item.Answer === 'string' ? item.Answer : item.Answer.text
      for (const [, source] of text.matchAll(/^```mermaid\s*\n([\s\S]*?)\n```/gm)) {
        try {
          const svg = renderMermaidSVG(source, {
            transparent: true,
            bg: c.panel,
            fg: c.message,
            border: c.accent,
            surface: c.surface,
            line: c.text_secondary,
            accent: c.text_secondary,
            font: 'sans-serif',
            padding: 20,
            layerSpacing: 70,
          })
          result[source] = 'data:image/svg+xml,' + encodeURIComponent(svg.replace(/@import[^\n]+/g, ''))
        } catch {
          /* The code block remains readable when a diagram is unsupported. */
        }
      }
    }
  return result
}
const themes = ['ferra', 'light'].map((name) => resolve(assets, `themes/${name}.toml`))

export default defineConfig({
  base: './',
  server: { fs: { allow: [import.meta.dirname, assets, gallery, ...fixtures, logo] } },
  plugins: [
    react(),
    botFiles,
    {
      name: 'desktop-resources',
      resolveId(id) {
        if (id === 'desktop:themes') return '\0desktop:themes'
      },
      load(id) {
        if (id !== '\0desktop:themes') return
        const rows = fixtures.flatMap((file): Fixture[] => {
          this.addWatchFile(file)
          return JSON.parse(readFileSync(file, 'utf8'))
        })
        const presets = themes.map((file) => {
          this.addWatchFile(file)
          const preset = parse(readFileSync(file, 'utf8'))
          return { ...preset, diagrams: diagrams(rows, preset.colors as Record<string, string>) }
        })
        return `export const [ferra, light] = ${JSON.stringify(presets)}`
      },
      generateBundle() {
        for (const path of ['fonts/OFL.txt', 'fonts/Inter-OFL.txt', 'agents/LICENSE-LobeHub']) {
          this.emitFile({
            type: 'asset',
            fileName: `licenses/${path}`,
            source: readFileSync(resolve(assets, path)),
          })
        }
      },
    },
  ],
})
