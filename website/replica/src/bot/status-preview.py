"""Open the standalone Bot prototype without Vite.

Run `python website/replica/src/bot/status-preview.py` from the checkout,
then open target/previews/bot-status-original.html. Pass an optional directory
containing the two pinned website assets to work offline.
"""

import base64
import hashlib
import mimetypes
import re
import sys
from pathlib import Path
from urllib.request import urlopen

BOT = Path(__file__).resolve().parent
ROOT = BOT.parents[3]
SITE = 'https://blog.koiro.xyz/sites/e-desktop/assets/'


def asset(name, digest):
    if len(sys.argv) > 1:
        data = (Path(sys.argv[1]) / name).read_bytes()
    else:
        with urlopen(SITE + name, timeout=30) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f'Unexpected website asset: {name}')
    return data.decode('utf-8')


def read(path):
    return (BOT / path).read_text(encoding='utf-8')


def uri(path):
    mime = mimetypes.guess_type(path)[0] or 'application/octet-stream'
    return f'data:{mime};base64,' + base64.b64encode(path.read_bytes()).decode()


def desktop():
    # These component names belong only to the pinned public replica, not Vite dev.
    js = asset('index-B_xf9for.js', 'de91d00c12207cf426d6b116d6599e0baf46ddb43740eeedb1d2da989ab5a33a')
    hooks = {
        'fb.createRoot(document.getElementById("root")).render(E.jsx($C,{}));export{E as j};': '',
        'showDiff:h},rx)': 'showDiff:h},demoBot.start)',
        'S?E.jsx(VC,{row:S': 'S?E.jsx(x==="workspace-bot"?demoBot.Bot:VC,{open:pe,rows:b,row:S',
        'ge.map(lt=>E.jsx(FC,': 'ge.map(lt=>E.jsx(lt.id==="workspace-bot"?demoBot.Row:FC,',
        'E.jsx(a1,{row:ge})': 'E.jsx(ge.id==="workspace-bot"?demoBot.Face:a1,{row:ge})',
    }
    for old, new in hooks.items():
        if js.count(old) != 1:
            raise ValueError(f'Unexpected replica hook: {old}')
        js = js.replace(old, new)
    gallery = ROOT / 'crates/e-desktop/assets/gallery'
    for path in [*gallery.glob('*'), ROOT / 'readme/logo.png']:
        pattern = rf'new URL\("{path.stem}-[\w-]+{re.escape(path.suffix)}",import.meta.url\).href'
        js = re.sub(pattern, '"' + uri(path) + '"', js)
    bloom = re.search("花火原版: '([^']+)", read('avatars/Character.tsx'))[1]
    js += read('status-preview.js').replace('__BLOOM__', bloom)
    return js + '''
const demoBot=statusPreview({React:ie,Desktop:XC,samples:_2,Composer:YC,Divider:u1,Agent:l1,Badge:a1,Copy:Wr,Markdown:wy,More:ug,Maximize:Tp,Restore:Np,PanelRight:Nb,Chevron:qo,originalStart:rx});fb.createRoot(document.getElementById('root')).render(E.jsx(demoBot.App,{}))'''


def styles():
    css = asset('index-C9j0-Zzz.css', '32b809ed6653b7972e42bf3c27f3c6cb1bb0c6a9b4a9301978af52f9afeb9bb9')
    for font in (ROOT / 'crates/e-native-ui/assets/fonts').glob('*.ttf'):
        css = re.sub(rf'\./{font.stem}-[\w-]+\.ttf', uri(font), css)
    bot = read('bot.css')
    rows = bot[bot.index('& .bot-row {'):bot.index('& .bot-row.selected small:not(.success)')]
    css += '\n.e-replica {' + rows.rsplit('\n', 1)[0] + '\n}\n'
    paper = 'crates/e-desktop/assets/attachments/paper.svg'
    css += read('output.css').replace('../../../../' + paper + '?inline', uri(ROOT / paper))
    css += read('status-preview.css')
    for icon in (BOT / 'status-icons').glob('*.svg'):
        css = css.replace('./status-icons/' + icon.name, uri(icon))
    return css


if __name__ == '__main__':
    output = ROOT / 'target/previews/bot-status-original.html'
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(
        '<!doctype html><html lang="zh-CN"><meta charset="utf-8">'
        '<meta name="viewport" content="width=device-width,initial-scale=1">'
        f'<title>花火 Bot · e Desktop</title><style>{styles()}</style>'
        f'<body><div id="root"></div><script type="module">{desktop()}</script></body></html>',
        encoding='utf-8',
    )
    print(output)
