import { spawnSync } from 'node:child_process'
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { basename, dirname, join } from 'node:path'
import { syncReleaseAssets } from './sync-release-assets.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const allowDirty = process.argv.includes('--allow-dirty')
const cargo = process.platform === 'win32' ? 'cargo.exe' : 'cargo'

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: root,
    stdio: 'inherit',
    shell: false,
    ...options,
  })
  if (result.error) throw result.error
  if (result.status !== 0) {
    const error = new Error(`${command} failed (${result.signal ?? result.status})`)
    error.exitCode = result.status ?? 1
    throw error
  }
  return result.stdout
}

function verify() {
  syncReleaseAssets({ check: true })
  run(process.execPath, ['tools/sync-protocol-contract.mjs', '--check'])
  const metadata = JSON.parse(run(cargo, [
    'metadata', '--no-deps', '--format-version', '1', '--locked',
  ], { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' }))
  const workspace = metadata.packages.filter((pkg) => metadata.workspace_members.includes(pkg.id))
  const publishable = workspace.filter(pkg => pkg.publish?.length !== 0)
  const remaining = new Map(publishable.map(pkg => [pkg.name, pkg]))
  const packages = []
  while (remaining.size) {
    const ready = [...remaining.values()].filter(pkg =>
      pkg.dependencies.every(dep => dep.kind === 'dev' || !remaining.has(dep.name)),
    )
    if (!ready.length) throw new Error('cycle in workspace package dependencies')
    for (const pkg of ready) {
      remaining.delete(pkg.name)
      packages.push(pkg)
    }
  }

  run(cargo, [
    'package',
    ...packages.flatMap(pkg => ['-p', pkg.name]),
    '--no-verify',
    '--locked',
    ...(allowDirty ? ['--allow-dirty'] : []),
  ])

  const packageRoot = join(metadata.target_directory, 'package')
  const verificationRoot = mkdtempSync(join(packageRoot, 'verify-'))
  try {
    const members = packages.map((pkg) => `${pkg.name}-${pkg.version}`)
    for (const member of members) {
      run('tar', ['-xzf', `${member}.crate`, '-C', basename(verificationRoot)], { cwd: packageRoot })
    }
    const server = packages.find((pkg) => pkg.name === 'e-server')
    syncReleaseAssets({
      check: true,
      mirrorRoot: join(verificationRoot, `e-server-${server.version}`, 'assets', 'bridge'),
    })

    // Only archived sources may satisfy internal dependencies, never crates.io or the checkout.
    const patches = packages.map((pkg, index) =>
      `${JSON.stringify(pkg.name)} = { path = ${JSON.stringify(members[index])} }`,
    )
    writeFileSync(join(verificationRoot, 'Cargo.toml'), [
      '[workspace]',
      `members = ${JSON.stringify(members)}`,
      'resolver = "2"',
      '',
      '[patch.crates-io]',
      ...patches,
      '',
    ].join('\n'))
    copyFileSync(join(root, 'Cargo.lock'), join(verificationRoot, 'Cargo.lock'))
    // Prune private workspace members and their unused dependencies before locked builds.
    if (publishable.length !== workspace.length) {
      run(cargo, ['update', '--workspace', '--offline'], { cwd: verificationRoot })
    }

    // Keep workspace and previous archive artifacts out of this verification.
    // Build separately so feature unification cannot hide missing dependencies.
    const targetDir = join(verificationRoot, 'target')
    for (const pkg of packages.filter((pkg) => pkg.name !== 'e-agent')) {
      run(cargo, [
        'build', '--package', pkg.name, '--locked', '--target-dir', targetDir,
      ], { cwd: verificationRoot })
    }
    const agent = packages.find((pkg) => pkg.name === 'e-agent')
    const installRoot = join(verificationRoot, 'install')
    run(cargo, [
      'install', '--path', `e-agent-${agent.version}`, '--debug', '--locked',
      '--target-dir', targetDir, '--root', installRoot,
    ], { cwd: verificationRoot })
    const suffix = process.platform === 'win32' ? '.exe' : ''
    for (const bin of ['e', 'e-server']) {
      run(join(installRoot, 'bin', bin + suffix), ['--help'], { cwd: verificationRoot })
    }
  } finally {
    rmSync(verificationRoot, { recursive: true, force: true })
  }
}

try {
  verify()
} catch (error) {
  console.error(error.message)
  process.exitCode = error.exitCode ?? 1
}
