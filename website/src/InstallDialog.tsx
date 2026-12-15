import { useEffect, useState, type RefObject } from 'react'
import { ArrowUpRight, Check, Copy, X } from 'lucide-react'
import type { Translate } from '../replica/src/simulation'

export const repository = 'https://github.com/gloridifice/e-agent'
const desktopCommands = `git clone --recursive ${repository}.git
cd e-agent
cargo build --release --locked -p e-agent --bin e-server
cargo build --release --locked -p e-desktop --bin e-desktop
.\\target\\release\\e-desktop.exe`

export function InstallDialog({ dialog, t }: { dialog: RefObject<HTMLDialogElement | null>; t: Translate }) {
  const [desktop, setDesktop] = useState(true)
  const [feedback, setFeedback] = useState<'copied' | 'manual' | null>(null)
  const command = desktop ? desktopCommands : 'cargo install e-agent --locked'
  useEffect(() => {
    if (!feedback) return
    const timer = setTimeout(() => setFeedback(null), 2200)
    return () => clearTimeout(timer)
  }, [feedback])
  async function copy() {
    try {
      await navigator.clipboard.writeText(command)
      setFeedback('copied')
    } catch {
      setFeedback('manual')
    }
  }
  return (
    <dialog
      className="install"
      ref={dialog}
      aria-labelledby="install-title"
      onClose={() => {
        setFeedback(null)
        setDesktop(true)
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) dialog.current?.close()
      }}
    >
      <div>
        <header>
          <h1 id="install-title">{t('安装方式', 'Install')}</h1>
          <button type="button" onClick={() => dialog.current?.close()} aria-label={t('关闭', 'Close')}>
            <X size={18} />
          </button>
        </header>
        <div className="platforms" role="group" aria-label={t('选择版本', 'Choose edition')}>
          <button
            type="button"
            aria-pressed={desktop}
            onClick={() => {
              setDesktop(true)
              setFeedback(null)
            }}
          >
            e Desktop
          </button>
          <button
            type="button"
            aria-pressed={!desktop}
            onClick={() => {
              setDesktop(false)
              setFeedback(null)
            }}
          >
            {t('终端版', 'Terminal')}
          </button>
        </div>
        <h2>
          {desktop
            ? t('Windows x64 · 从源码运行', 'Windows x64 · Build from source')
            : t('通过 Cargo 安装', 'Install with Cargo')}
        </h2>
        <p>
          {desktop
            ? t(
                '准备好 Git、Rust 和 Visual Studio C++ 构建工具，在 PowerShell 中运行：',
                'Install Git, Rust and Visual Studio C++ Build Tools, then run these commands in PowerShell:',
              )
            : t(
                '需要 Rust 和 Cargo。这条命令安装 e 和 e-server，不含桌面版。',
                'Requires Rust and Cargo. This installs e and e-server, not the desktop app.',
              )}
        </p>
        <div className="commands">
          <pre>
            <code>{command}</code>
          </pre>
          <button type="button" onClick={copy} aria-live="polite">
            {feedback === 'copied' ? <Check size={15} /> : <Copy size={15} />}
            {feedback === 'copied'
              ? t('已复制', 'Copied')
              : feedback === 'manual'
                ? t('请手动复制', 'Select and copy manually')
                : t('复制命令', 'Copy commands')}
          </button>
        </div>
        <footer>
          <a
            href={
              desktop
                ? `${repository}/blob/master/doco/guides/development.md#native-desktop-windows`
                : `${repository}#install`
            }
            target="_blank"
            rel="noopener noreferrer"
          >
            {t('配置说明', 'Setup guide')}
            <ArrowUpRight size={14} />
          </a>
          {!desktop && (
            <a href={`${repository}/releases/latest`} target="_blank" rel="noopener noreferrer">
              {t('下载预编译包', 'Download binaries')}
              <ArrowUpRight size={14} />
            </a>
          )}
        </footer>
      </div>
    </dialog>
  )
}
