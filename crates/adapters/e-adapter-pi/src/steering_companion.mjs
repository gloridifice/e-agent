export default function registerSharedSteering(pi) {
  const command = "__pie_shared_steer_v4";
  const customType = "pie-shared-steer";
  const withdrawn = new Set();
  let pending;
  let active = false;

  // Pi has no selective dequeue. Redact before persistence and omit the
  // redacted entry from every later model context, even after resume.
  pi.on("message_end", ({ message }) => {
    if (message.role !== "custom" || message.customType !== customType) return;
    const id = message.details?.id;
    if (pending === id) pending = undefined;
    if (withdrawn.delete(id)) {
      return { message: { ...message, content: [], details: { id, withdrawn: true } } };
    }
  });
  pi.on("context", ({ messages }) => {
    const kept = messages.filter(m => !(m.role === "custom" && m.customType === customType && m.details?.withdrawn === true));
    if (kept.length !== messages.length) return { messages: kept };
  });
  pi.on("agent_start", () => { active = true; });
  pi.on("agent_end", () => { active = false; });
  pi.on("agent_settled", () => {
    active = false;
    // Settlement without a final message is not a withdrawal receipt. If Pi
    // later flushes this entry, it must not carry the old input into a new run.
    if (pending !== undefined) withdrawn.add(pending);
    pending = undefined;
  });
  pi.registerCommand(command, {
    description: "Internal application steering",
    handler: async (args, ctx) => {
      const { id, text, cancel } = JSON.parse(args);
      if (typeof id !== "string" || !/^e-steer-[0-9a-f]{32}$/.test(id)) {
        throw new Error("Invalid steering identity");
      }
      if (cancel === true) {
        if (pending !== id) {
          ctx.ui.setStatus(command, `${id} too_late`);
          return;
        }
        withdrawn.add(id);
        pending = undefined;
        ctx.ui.setStatus(command, `${id} withdrawn`);
        return;
      }
      if (typeof text !== "string" || !text.trim() || pending || withdrawn.has(id)) {
        throw new Error("Invalid steering input");
      }
      if (!active || ctx.isIdle() || withdrawn.size >= 1024) {
        ctx.ui.setStatus(command, `${id} deferred`);
        return;
      }
      pending = id;
      pi.sendMessage({ customType, content: text, display: false, details: { id } },
        { deliverAs: "steer", triggerTurn: true });
      ctx.ui.setStatus(command, `${id} sending`);
    },
  });
}
