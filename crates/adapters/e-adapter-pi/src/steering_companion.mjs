export default function registerSharedSteering(pi) {
  const command = "__pie_shared_steer_v4";
  const customType = "pie-shared-steer";
  // Keep tombstones for the binding lifetime, never evict a replay fence.
  const receipts = new Map();
  let pending;
  let active = false;

  function revoke() {
    if (!pending) return;
    receipts.set(pending.id, "withdrawn");
    pending = undefined;
  }

  // Pi has no selective dequeue. Redact before persistence and omit the
  // redacted entry from every later model context, even after resume.
  pi.on("message_end", ({ message }) => {
    if (message.role !== "custom" || message.customType !== customType) return;
    const id = message.details?.id;
    if (pending && pending.id === id && message.content === pending.text && Date.now() < pending.expires) {
      receipts.set(id, "consumed");
      pending = undefined;
      return;
    }
    if (pending?.id === id) revoke();
    return { message: { ...message, content: [], details: { id, withdrawn: true } } };
  });
  pi.on("context", ({ messages }) => {
    const kept = messages.filter(m => !(m.role === "custom" && m.customType === customType && m.details?.withdrawn === true));
    if (kept.length !== messages.length) return { messages: kept };
  });
  pi.on("agent_start", () => { active = true; });
  pi.on("agent_end", () => { active = false; });
  pi.on("agent_settled", () => {
    active = false;
    revoke();
  });
  pi.registerCommand(command, {
    description: "Internal application steering",
    handler: async (args, ctx) => {
      const { id, text, cancel, check, skip, expires } = JSON.parse(args);
      if (typeof id !== "string" || !/^e-steer-[0-9a-f]{32}$/.test(id)) {
        throw new Error("Invalid steering identity");
      }
      const report = status => ctx.ui.setStatus(command, `${id} ${status}`);
      if (skip === true) {
        if (pending?.id === id) revoke();
        if (!receipts.has(id) && receipts.size < 65536) receipts.set(id, "withdrawn");
        return;
      }
      if (cancel === true) {
        if (pending?.id !== id) return report("too_late");
        revoke();
        return report("withdrawn");
      }
      if (check === true || receipts.has(id)) {
        const receipt = receipts.get(id);
        // A tombstone is not a controller withdrawal receipt.
        if (receipt && receipt !== "withdrawn") report(receipt);
        return;
      }
      if (pending && Date.now() >= pending.expires) revoke();
      if (typeof text !== "string" || !text.trim() || !Number.isSafeInteger(expires) || pending) {
        throw new Error("Invalid steering input");
      }
      if (receipts.size >= 65536) return report("deferred");
      if (Date.now() >= expires) {
        receipts.set(id, "withdrawn");
        return;
      }
      if (!active || ctx.isIdle()) {
        receipts.set(id, "deferred");
        return report("deferred");
      }
      pending = { id, text, expires };
      receipts.set(id, "sending");
      pi.sendMessage({ customType, content: text, display: false, details: { id } },
        { deliverAs: "steer", triggerTurn: true });
      report("sending");
    },
  });
}
