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
const mobileMark = resolve(import.meta.dirname, '../crates/e-mobile/assets/mark.svg')
const gallery = resolve(desktop, 'assets/gallery')
const attachments = resolve(desktop, 'assets/attachments')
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
const themes = ['ferra', 'dark', 'light', 'daylight']

export default defineConfig({
  base: './',
  build: { rollupOptions: { input: ['index.html', 'settings-demo.html'] } },
  server: { fs: { allow: [import.meta.dirname, assets, mobileMark, gallery, attachments, ...fixtures, logo] } },
  plugins: [
    react(),
    botFiles,
    {
      name: 'desktop-resources',
      resolveId(id) {
        if (['desktop:themes', 'desktop:keys', 'desktop:settings'].includes(id)) return '\0' + id
      },
      load(id) {
        if (id === '\0desktop:settings') {
          const source = (path: string) => {
            const file = resolve(import.meta.dirname, '..', path)
            this.addWatchFile(file)
            return readFileSync(file, 'utf8').replaceAll('\r\n', '\n')
          }
          const manifest = parse(source('Cargo.toml'))
          const { package: pkg } = manifest.workspace as { package: { version: string } }
          const constants = source('crates/e-runtime/src/delegation_guidance.rs') + source('crates/e-desktop/src/prompts.rs')
          const limit = Number(constants.match(/pub const MAX_SECTION_BYTES: usize = ([\d_]+);/)?.[1].replaceAll('_', ''))
          if (!Number.isSafeInteger(limit)) throw new Error('Missing prompt byte limit')
          const templates = ['DELEGATION', 'LIFECYCLE', 'COMMAND', 'SPAWN', 'CHART', 'IMAGE', 'LINKS'].map(name => {
            const literal = constants.split(`pub const ${name}: &str = "`)[1]?.split('";')[0]
            if (!literal) throw new Error(`Missing prompt template: ${name}`)
            return JSON.parse('"' + literal.replace(/\\\n\s*/g, '').replaceAll('\n', '\\n') + '"')
          })
          return `export const version = ${JSON.stringify(pkg.version)}; export const promptLimit = ${limit}; export const templates = ${JSON.stringify(templates)}`
        }
        if (id === '\0desktop:keys') {
          const file = resolve(import.meta.dirname, '../crates/e-frontend/assets/default_key_mapping.toml')
          this.addWatchFile(file)
          const { global, message, desktop } = parse(readFileSync(file, 'utf8'))
          return `export default ${JSON.stringify({ global, message, desktop })}`
        }
        if (id !== '\0desktop:themes') return
        const rows = fixtures.flatMap((file): Fixture[] => {
          this.addWatchFile(file)
          return JSON.parse(readFileSync(file, 'utf8'))
        })
        return themes.map((name) => {
          const file = resolve(assets, `themes/${name === 'daylight' ? 'light' : name}.toml`)
          this.addWatchFile(file)
          const preset = parse(readFileSync(file, 'utf8'))
          if (name === 'daylight') {
            const palette = resolve(desktop, 'assets/themes/light.toml')
            this.addWatchFile(palette)
            Object.assign(preset, parse(readFileSync(palette, 'utf8')))
          }
          const data = { ...preset, diagrams: diagrams(rows, preset.colors as Record<string, string>) }
          return `export const ${name} = ${JSON.stringify(data)}`
        }).join('\n')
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
