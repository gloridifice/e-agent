import { randomUUID } from "node:crypto";

export default function registerTextGeneration(pi) {
  const active = new Set();
  pi.on("session_shutdown", () => {
    for (const controller of active) controller.abort();
    active.clear();
  });
  pi.registerCommand("__pie_btw_v1", {
    description: "Internal title and checkpoint generation",
    handler: async (args, ctx) => {
      const { id, sessionId, question, instruction, maxTokens } = JSON.parse(args);
      if (typeof id !== "string" || !/^pie-btw-\d+$/.test(id) || sessionId !== ctx.sessionManager.getSessionId()) return;
      const publish = (ok, text = "") => ctx.ui.setStatus("pie-btw-v1", JSON.stringify({ id, sessionId, ok, text }));
      if (typeof instruction !== "string" || !Number.isInteger(maxTokens) || maxTokens <= 0 || maxTokens > 2048
          || !ctx.model || typeof ctx.modelRegistry.streamSimple !== "function"
          || typeof question !== "string" || !question.trim() || Buffer.byteLength(question) > 65536 || active.size >= 3) return publish(false);
      const controller = new AbortController();
      active.add(controller);
      const timer = setTimeout(() => controller.abort(), 10_000);
      try {
        const stream = ctx.modelRegistry.streamSimple(ctx.model, {
          systemPrompt: instruction,
          messages: [{ role: "user", content: question, timestamp: Date.now() }], tools: [],
        }, { maxTokens, sessionId: randomUUID(), cacheRetention: "none", signal: controller.signal });
        // A custom provider may ignore cancellation.
        const result = await Promise.race([stream.result(), new Promise((_, reject) => {
          controller.signal.throwIfAborted();
          controller.signal.addEventListener("abort", () => reject(controller.signal.reason), { once: true });
        })]);
        if (!active.has(controller)) return;
        if (controller.signal.aborted || result.stopReason !== "stop") return publish(false);
        const text = result.content.filter(part => part.type === "text").map(part => part.text).join("\n");
        if (!text.trim() || Buffer.byteLength(text) > 256 * 1024) return publish(false);
        publish(true, text);
      } catch {
        if (active.has(controller)) publish(false);
      } finally {
        clearTimeout(timer);
        active.delete(controller);
      }
    },
  });
}
