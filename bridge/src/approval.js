export function installApprovalRelay(ctx, { conns, send }) {
  let sequence = 0
  ctx.on('approval/request', (req, next) => {
    const conn = conns.findAgent(req.agent.id)
    if (!conn) return next()
    if (req.signal?.aborted) return Promise.resolve('cancelled')
    const id = `approval-${++sequence}`
    return new Promise((resolve) => {
      const done = (outcome) => {
        if (!conn.pending.delete(id)) return
        req.signal?.removeEventListener('abort', abort)
        resolve(outcome)
      }
      const abort = () => {
        done('cancelled')
        send(conn.ws, { type: 'approval-withdrawn', id })
      }
      conn.pending.set(id, done)
      req.signal?.addEventListener('abort', abort, { once: true })
      send(conn.ws, {
        type: 'approval', id, toolName: req.toolName,
        reason: req.reason ?? '', callId: req.callId,
      })
    })
  })
}
