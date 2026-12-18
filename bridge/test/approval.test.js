import { test } from 'node:test'
import assert from 'node:assert/strict'
import { installApprovalRelay } from '../src/approval.js'

test('native abort withdraws only the live approval and a late answer cannot grant it', async () => {
  const conn = { pending: new Map() }
  const frames = []
  let ask
  installApprovalRelay({ on: (_, handler) => { ask = handler } }, {
    conns: { findAgent: () => conn }, send: (_, message) => frames.push(message),
  })
  const first = new AbortController()
  const second = new AbortController()
  const request = { agent: { id: 'a' }, toolName: 'bash', callId: 'call' }
  const a = ask({ ...request, signal: first.signal })
  const b = ask({ ...request, signal: second.signal })
  const late = conn.pending.get(frames[0].id)
  first.abort()
  late('allowed-once')
  conn.pending.get(frames[1].id)('rejected')
  second.abort()
  assert.deepEqual(await Promise.all([a, b]), ['cancelled', 'rejected'])
  assert.deepEqual(frames.slice(2), [{ type: 'approval-withdrawn', id: frames[0].id }])
  assert.equal(conn.pending.size, 0)
})
