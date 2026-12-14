// Sign only on the protected release runner. Never pass the key as an argument.
import { createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import assert from 'node:assert/strict'

const [, , mode, dir] = process.argv
const file = join(dir, 'latest.json')
const bytes = readFileSync(file)
const encoded = key => key.export({ type: 'spki', format: 'der' }).toString('base64')
const trusted = () => createPublicKey({ key: Buffer.from(process.env.UPDATE_PUBLIC_KEY, 'base64'), format: 'der', type: 'spki' })
let publicKey
if (mode === 'verify') {
  publicKey = trusted()
} else {
  assert(['test-sign', 'sign'].includes(mode))
  const key = mode === 'test-sign' ? generateKeyPairSync('ed25519').privateKey :
    createPrivateKey({ key: Buffer.from(process.env.UPDATE_PRIVATE_KEY, 'base64'), format: 'der', type: 'pkcs8' })
  assert.equal(key.asymmetricKeyType, 'ed25519')
  publicKey = createPublicKey(key)
  if (mode === 'sign') {
    assert.equal(encoded(publicKey), encoded(trusted()), 'Signing key does not match the release key')
    assert.equal(`v${JSON.parse(bytes).version}`, process.env.RELEASE_TAG)
  } else {
    writeFileSync(join(dir, 'test-public-key.txt'), encoded(publicKey))
  }
  writeFileSync(`${file}.sig`, sign(null, bytes, key))
}
assert.equal(publicKey.asymmetricKeyType, 'ed25519')
assert(verify(null, bytes, publicKey, readFileSync(`${file}.sig`)), 'Invalid release manifest signature')
