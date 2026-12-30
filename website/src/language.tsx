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
  install: ['下载', 'Download', 'ダウンロード', 'Télécharger'],
  closeDialog: ['关闭', 'Close', '閉じる', 'Fermer'],
  version: ['版本', 'Version', 'バージョン', 'Version'],
  desktop: ['桌面版', 'Desktop', 'デスクトップ', 'Bureau'],
  terminal: ['仅终端', 'Terminal only', '端末のみ', 'Terminal seul'],
  includes: ['已包含终端版和本地服务，无需单独安装。', 'Includes the terminal app and local service.', 'ターミナル版とローカルサービスを同梱しています。', 'Le terminal et le service local sont inclus.'],
  terminalNote: ['解压后将 e 和 e-server 放在 PATH 的同一目录下。', 'Extract e and e-server together into a folder on your PATH.', 'e と e-server を PATH 上の同じフォルダーに展開します。', 'Décompressez e et e-server dans le même dossier du PATH.'],
  setup: ['安装程序 .exe', 'Installer .exe', 'インストーラー .exe', 'Installeur .exe'],
  portable: ['便携版 .zip', 'Portable .zip', 'ポータブル .zip', 'Portable .zip'],
  recommended: ['推荐', 'Recommended', '推奨', 'Recommandé'],
  selectPackage: ['选择下载命令对应的包', 'Select package for the download command', 'ダウンロードコマンドの対象を選択', 'Choisir le fichier pour la commande'],
  allReleases: ['所有版本', 'All releases', '全バージョン', 'Toutes les versions'],
  notes: ['发行说明', 'Release notes', 'リリースノート', 'Notes de version'],
  copy: ['复制', 'Copy', 'コピー', 'Copier'],
  copied: ['已复制', 'Copied', 'コピー済み', 'Copié'],
  copyError: ['请手动复制', 'Copy manually', '手動でコピー', 'Copiez manuellement'],
  retry: ['重试', 'Retry', '再試行', 'Réessayer'],
  offline: ['暂时无法获取版本列表，当前显示的是已核实的旧快照。', 'Could not refresh releases. Showing a saved version.', '更新できないため、保存済みのバージョンを表示しています。', 'Actualisation impossible. Affichage d’une version enregistrée.'],
  loading: ['正在获取版本列表…', 'Loading releases…', 'バージョンを取得中…', 'Chargement des versions…'],
  unavailable: ['该版本没有对应的包，请切换平台、版本或客户端。', 'No matching package. Try another platform, version or edition.', '該当するパッケージがありません。別の OS、バージョン、種類を選択してください。', 'Aucun fichier correspondant. Changez de système, de version ou d’édition.'],
  botNote: ['把任务交给工作区 Bot。它会在独立会话中安排工作，你可以随时查看进度、打开会话或收取报告。', 'Give your workspace Bot a task. Follow each session in Status, open it to take a closer look, or come back for the report.', 'ワークスペースの Bot に作業を頼むと、個別のセッションに割り振ります。進捗を確認し、セッションを開いたり、レポートを受け取ったりできます。', 'Confiez une tâche au Bot du projet. Suivez les sessions, ouvrez-les pour voir le travail en cours ou consultez le rapport.'],
  tryBot: ['体验工作区 Bot', 'Try Workspace Bot', 'Bot を試す', 'Essayer le Bot'],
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
    '离屏滚动耗时（P50）',
    'Offscreen scroll time (P50)',
    'オフスクリーンでのスクロール時間（P50）',
    'Temps de défilement hors écran (P50)',
  ],
  idle: [
    '打开 10 个会话时的空闲内存（USS）',
    'Idle memory with 10 tabs open (USS)',
    '10 タブを開いた状態の待機時メモリ（USS）',
    'Mémoire au repos avec 10 onglets ouverts (USS)',
  ],
  scrollNote: [
    '在含 2,000 条消息的模拟对话中，从派发滚动事件计时到 GPU 画面回读完成，不含屏幕显示。取 7 轮测试各自 P50 的中位数。',
    'We timed scrolling a 2,000-message mock conversation from event dispatch through GPU readback, excluding display time. Median of the per-run P50s across seven runs.',
    '2,000 件の模擬メッセージで、スクロールイベントの送出から GPU の描画結果の読み戻しまでを計測。画面表示は含みません。7 回の測定で得た P50 の中央値です。',
    'Pour 2 000 messages simulés, du début du défilement à la récupération de l’image depuis le GPU, hors affichage à l’écran. Médiane des P50 de sept essais.',
  ],
  memoryNote: [
    '独立启动 7 次隐藏的模拟窗口，每次空闲时采样 5 次，先取各轮中位数，再取 7 轮中位数。仅计桌面进程的私有驻留内存，不含 e-server、智能体和显存。',
    'Median of seven hidden mock runs, each using the median of five idle readings. Desktop process only, excluding e-server, agents and GPU memory.',
    '非表示のデモを 7 回起動し、待機時に各 5 回測定。各回の中央値から全体の中央値を求めました。デスクトッププロセスのみが対象で、e-server、エージェント、GPU メモリは含みません。',
    'Sept essais en fenêtre masquée avec des sessions simulées. Médiane des cinq relevés au repos par essai, puis des sept résultats. Hors e-server, agents et mémoire GPU.',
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
