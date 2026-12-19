import { Languages } from 'lucide-react'
import { languages as replicaLanguages, languageNames as replicaNames, type Language as ReplicaLanguage } from '../replica/src/i18n'

const languages = [...replicaLanguages, 'ja', 'fr'] as const
const languageNames = { ...replicaNames, ja: '日本語', fr: 'Français' }
export type Language = (typeof languages)[number]

export function replicaLanguage(language: Language): ReplicaLanguage {
  return language === 'zh-CN' ? 'zh-CN' : 'en'
}

const messages = {
  language: ['网站语言', 'Site language', 'サイトの言語', 'Langue du site'],
  install: ['安装', 'Install', 'インストール', 'Installer'],
  home: ['首页', 'Home', 'ホーム', 'Accueil'],
  back: ['返回首页', 'Back home', 'ホームに戻る', 'Retour à l’accueil'],
  demo: ['产品体验', 'Interactive demo', '操作デモ', 'Démo interactive'],
  details: ['详情', 'Details', '詳細', 'Détails'],
  product: ['产品详情', 'Product details', '製品の詳細', 'Détails du produit'],
  close: ['关闭详情', 'Close details', '詳細を閉じる', 'Fermer les détails'],
  pause: ['暂停海浪', 'Pause waves', '波を一時停止', 'Mettre les vagues en pause'],
  play: ['播放海浪', 'Play waves', '波を再生', 'Animer les vagues'],
  fullscreen: ['全屏', 'Fullscreen', '全画面表示', 'Plein écran'],
  exitFullscreen: ['退出全屏', 'Exit fullscreen', '全画面表示を終了', 'Quitter le plein écran'],
  try: ['体验产品', 'Try e Desktop', 'e Desktop を試す', 'Essayer e Desktop'],
  tagline: [
    '高性能、低占用、注意力友好的\u200b多 Agent Harness 前端',
    'A fast, lightweight UI for multiple agent harnesses, built for focus',
    '複数のエージェントハーネスに対応した、\u200b軽快で集中しやすいフロントエンド',
    'Une interface rapide et légère pour piloter plusieurs agents sans distraction',
  ],
  native: ['原生多智能体', 'Native Multi-Agent', 'マルチエージェント', 'Espace natif'],
  workspace: ['工作台', 'Workspace', '作業環境', 'multi-agent'],
  built: ['基于', 'Built with', '開発基盤', 'Conçu avec'],
  scrollTime: [
    '单次滚动处理耗时',
    'Scroll processing time',
    'スクロール処理時間',
    'Temps de traitement du défilement',
  ],
  idle: [
    '空闲时的私有驻留内存',
    'Idle private memory (USS)',
    '待機時の専有メモリ（USS）',
    'Mémoire privée au repos (USS)',
  ],
  scrollNote: [
    '在含 2,000 条记录的对话中测试滚动。取 7 轮 Release 测试各自 P50 的中位数，不代表端到端输入延迟。',
    'Scrolling a 2,000-item conversation. Median of the per-run P50s across seven Release runs, not end-to-end input latency.',
    '2,000 件の会話履歴で測定。Release 版で 7 回実行した各 P50 の中央値です。入力から表示までの遅延ではありません。',
    'Défilement sur 2 000 entrées. Médiane des P50 de sept essais en mode Release, hors latence de bout en bout.',
  ],
  memoryNote: [
    '独立启动 7 次隐藏的模拟窗口，每次空闲时采样 5 次，取桌面进程 USS 的中位数。不含 e-server、智能体和显存。',
    'Median USS of the desktop process over seven hidden mock runs, with five idle readings per run. Excludes e-server, agents and GPU memory.',
    '非表示のデモを 7 回起動し、待機時に各 5 回測定したデスクトッププロセスの USS の中央値です。e-server、エージェント、GPU メモリは含みません。',
    'USS médiane du processus de bureau : sept démos masquées, cinq relevés au repos par essai. Hors e-server, agents et mémoire GPU.',
  ],
  recorded: ['历史实测', 'Recorded benchmark', '過去の実測値', 'Mesure antérieure'],
  train: ['列车', 'Train', '列車', 'Train'],
  beacon: ['灯塔', 'Beacon', '灯台', 'Phare'],
  cabin: ['小屋', 'Cabin', '山小屋', 'Chalet'],
  galleryNote: [
    '连续读取的图片会在对话中成组显示。点击缩略图打开大图，按 Esc 返回对话。',
    'Images read in sequence appear together in the conversation. Click a thumbnail to open the viewer. Press Esc to return to the conversation.',
    '連続して読み込んだ画像は会話内にまとめて表示されます。サムネイルをクリックして開き、Esc キーで会話に戻れます。',
    'Les images lues à la suite sont regroupées dans la conversation. Cliquez sur une vignette pour l’agrandir. Échap permet de revenir à la conversation.',
  ],
  auditNote: [
    '这次编辑把整句搜索改成了按空格分词。打开编辑记录，可以逐行核对当时删除和新增的代码。',
    'This edit splits a search into words. Open its saved diff to see exactly which lines were removed and added.',
    'この編集では検索語を空白で分割するように変更しました。差分を開くと、削除と追加を行ごとに確認できます。',
    'Cette modification découpe la recherche en mots. Ouvrez le diff enregistré pour examiner les lignes ajoutées ou supprimées.',
  ],
  focusNote: [
    '回答完成后，较长的工具记录只保留开头和结尾各三行。点开中间的折叠行，就能查看完整过程。',
    'Once the answer arrives, long activity lists show the first and last three rows. Expand the middle to see the rest.',
    '回答が届くと、長い処理履歴は最初と最後の各 3 行にまとまります。中央を展開するとすべての行を確認できます。',
    'Après la réponse, seules les trois premières et les trois dernières lignes restent visibles. Dépliez le milieu pour tout lire.',
  ],
  openGallery: ['打开图库', 'Open gallery', 'ギャラリーを開く', 'Ouvrir la galerie'],
  viewDiff: ['查看完整差异', 'View full diff', '差分をすべて表示', 'Voir le diff complet'],
  viewActivity: ['查看工具记录', 'View activity', '処理履歴を見る', 'Voir l’activité'],
  thinking: ['思考', 'Thinking', '思考', 'Réflexion'],
  collapse: ['收起', 'Collapse', '折りたたむ', 'Réduire'],
  showRows: ['展开 {n} 行', 'Show {n} rows', '{n} 行を表示', 'Afficher {n} lignes'],
} satisfies Record<string, [zh: string, en: string, ja: string, fr: string]>

export function siteText(language: Language) {
  const column = languages.indexOf(language)
  return (key: keyof typeof messages) => messages[key][column]
}

export type Translate = ReturnType<typeof siteText>

export function initialLanguage(saved: string | null): Language {
  const selected = languages.find((code) => code === saved)
  if (selected) return selected
  for (const tag of navigator.languages) {
    const match = languages.find((code) => code.split('-')[0] === tag.toLowerCase().split('-')[0])
    if (match) return match
  }
  return 'en'
}

export function LanguagePicker({
  language,
  change,
}: {
  language: Language
  change: (value: Language) => void
}) {
  const label = siteText(language)('language')
  return (
    <label className="language-picker" title={label}>
      <Languages aria-hidden size={18} />
      <span aria-hidden>{language === 'zh-CN' ? '中' : language.toUpperCase()}</span>
      <select aria-label={label} value={language} onChange={(e) => change(e.target.value as Language)}>
        {languages.map((code) => (
          <option key={code} lang={code} value={code}>
            {languageNames[code]}
          </option>
        ))}
      </select>
    </label>
  )
}
