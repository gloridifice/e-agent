import { randomUUID } from "node:crypto";

// Serialize parallel calls: a native confirmation has one live owner at a time.
export default function registerPermissions(pi) {
  let tail = Promise.resolve();
  pi.on("session_start", (_event, ctx) => {
    ctx.ui.setStatus("__PIE_PERMISSION_TAG__-ready", ctx.sessionManager.getSessionId());
  });
  pi.on("tool_call", (event, ctx) => {
    const check = async () => {
      const denied = { block: true, reason: "Tool call not approved by e." };
      const background = globalThis[Symbol.for("pie.background-command")]?.getStore();
      if (background && (event.toolName !== "bash" || event.parentToolCallId !== background.call ||
          ctx.sessionManager.getSessionId() !== background.session)) return denied;
      const signal = background
        ? AbortSignal.any([background.signal, AbortSignal.timeout(120_000)])
        : ctx.signal;
      if (signal?.aborted || !ctx.hasUI) return denied;
      const nonce = randomUUID();
      const identity = { id: event.toolCallId, tool: event.toolName, nonce, background: background?.task_id };
      if (!event.input || typeof event.input !== "object" || Array.isArray(event.input)) return denied;
      let message = JSON.stringify({ ...identity, input: event.input });
      if (Buffer.byteLength(message) > 60000) {
        message = JSON.stringify({ ...identity, omitted: true });
        if (Buffer.byteLength(message) > 60000) return denied;
      }
      let allowed = false;
      try {
        const title = "__PIE_PERMISSION_TAG__" + (background ? "-background" : "");
        allowed = await ctx.ui.confirm(title, message, { signal }) === true && !signal?.aborted;
      } catch {}
      ctx.ui.setStatus("__PIE_PERMISSION_TAG__-result", JSON.stringify({ id: event.toolCallId, nonce, allowed }));
      return allowed ? undefined : denied;
    };
    const result = tail.then(check, check);
    tail = result.then(() => {});
    return result;
  });
}
