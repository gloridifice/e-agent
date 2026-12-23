import { randomUUID } from "node:crypto";

// Serialize parallel calls: a native confirmation has one live owner at a time.
export default function registerPermissions(pi) {
  let tail = Promise.resolve();
  const receipts = "__PIE_PERMISSION_RECEIPT__" === "enabled";
  if (receipts) {
    pi.on("session_start", (_event, ctx) => {
      ctx.ui.setStatus("__PIE_PERMISSION_TAG__-ready", ctx.sessionManager.getSessionId());
    });
  }
  pi.on("tool_call", (event, ctx) => {
    const check = async () => {
      const denied = { block: true, reason: "Tool call not approved by e." };
      if (ctx.signal?.aborted || !ctx.hasUI) return denied;
      try {
        const nonce = receipts ? randomUUID() : undefined;
        const message = JSON.stringify({
          id: event.toolCallId,
          tool: event.toolName,
          input: event.input,
          nonce,
        });
        if (Buffer.byteLength(message) > 60000) return denied;
        const approved = await ctx.ui.confirm("__PIE_PERMISSION_TAG__", message, { signal: ctx.signal });
        const allowed = approved === true && !ctx.signal?.aborted;
        if (receipts) {
          ctx.ui.setStatus("__PIE_PERMISSION_TAG__-result", JSON.stringify({ id: event.toolCallId, nonce, allowed }));
        }
        if (allowed) return;
      } catch {}
      return denied;
    };
    const result = tail.then(check, check);
    tail = result.then(() => {});
    return result;
  });
}
