import { test } from 'node:test'
import assert from 'node:assert/strict'
import { discover } from '../src/releases.ts'

function release(version) {
  return { tag_name: `v${version}`, prerelease: false, draft: false, assets: [
    { name: `e-desktop-${version}-windows-x64-setup.exe` }, { name: 'SHA256SUMS' },
  ] }
}

test('serves the first readable catalog, then merges a newer slow publisher without opaque probes', async t => {
  const github = Promise.withResolvers()
  const snapshots = []
  const requests = []
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    requests.push([url, options.mode])
    if (url.includes('api.github.com')) return github.promise
    return Response.json([release('1.9.0')])
  })
  const pending = discover(new AbortController().signal, entries => snapshots.push(entries))
  await new Promise(resolve => setImmediate(resolve))
  github.resolve(Response.json([release('1.9.0'), release('1.10.0')]))
  await pending
  assert.equal(snapshots[0][0].preferred, 'Gitee')
  assert.deepEqual(snapshots.at(-1).map(r => [r.tag, r.preferred, r.mirrored]), [
    ['v1.10.0', 'GitHub', false], ['v1.9.0', 'Gitee', true],
  ])
  assert.ok(requests.every(([, mode]) => mode !== 'no-cors'))
})

test('follows Gitee total_page, keeps good pages on later failure, rejects missing assets', async t => {
  t.mock.method(globalThis, 'fetch', async url => {
    const { hostname, searchParams } = new URL(url)
    if (hostname === 'api.github.com') return new Response(null, { status: 403 })
    const page = Number(searchParams.get('page'))
    if (page > 2) throw Error('offline')
    const entries = page === 1 ? [release('1.0.0'), { ...release('2.0.0'), assets: null },
      { ...release('3.0.0'), assets: undefined }, { ...release('4.0.0'), assets: [] }] : [release('1.1.0')]
    return Response.json(entries, { headers: { total_page: '3' } })
  })
  let releases
  await discover(new AbortController().signal, entries => { releases = entries })
  assert.deepEqual(releases.map(r => r.tag), ['v1.1.0', 'v1.0.0'])
})
