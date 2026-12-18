// Serialize parallel calls: a native confirmation has one live owner at a time.
export default function registerPermissions(pi) {
  let tail = Promise.resolve();
  pi.on("tool_call", (event, ctx) => {
    const check = async () => {
      const denied = { block: true, reason: "Tool call not approved by e." };
      if (ctx.signal?.aborted || !ctx.hasUI) return denied;
      try {
        const message = JSON.stringify({
          id: event.toolCallId,
          tool: event.toolName,
          input: event.input,
        });
        if (Buffer.byteLength(message) > 60000) return denied;
        const approved = await ctx.ui.confirm("__PIE_PERMISSION_TAG__", message, { signal: ctx.signal });
        if (approved === true && !ctx.signal?.aborted) return;
      } catch {}
      return denied;
    };
    const result = tail.then(check, check);
    tail = result.then(() => {});
    return result;
  });
}
