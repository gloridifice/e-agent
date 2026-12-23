import { getPackageDir } from "@earendil-works/pi-coding-agent";

import registerBtw from "./pie-btw-companion.mjs";
import registerMcpControls from "./pie-mcp-companion.mjs";
import registerSideControls from "./pie-side-companion.mjs";
import { createDelegation, registerManagedDelegation } from "./pie-subagents.mjs";

function registerDelegationSwitch(pi) {
  let retired = false;
  let serial = Promise.resolve();
  const publish = (ctx, changed = false) => ctx.ui.setStatus("pie-subagents-v1", JSON.stringify({
    sessionId: ctx.sessionManager.getSessionId(), enabled: runtime.enabled,
    entries: runtime.entries(), changed,
  }));
  const runtime = createDelegation(pi, publish, getPackageDir());
  pi.on("session_start", (_event, ctx) => {
    runtime.enable();
    publish(ctx);
  });
  pi.registerCommand("subagent", {
    description: "Toggle background agents, or set /subagent on|off",
    handler: (args, ctx) => {
      const change = async () => {
        if (retired) return;
        const arg = args.trim();
        if (!["", "on", "off"].includes(arg)) {
          ctx.ui.notify("Usage: /subagent [on|off]", "error");
          return;
        }
        const enable = arg === "on" || (!arg && !runtime.enabled);
        if (enable === runtime.enabled) return;
        if (enable) runtime.enable();
        else await runtime.disable(ctx);
        if (!retired) publish(ctx, true);
      };
      serial = serial.then(change).catch((e) => ctx.ui.notify(`Subagent switch failed: ${e.message}`, "error"));
      return serial;
    },
  });
  pi.on("session_shutdown", async () => {
    retired = true;
    await runtime.shutdown();
  });
}

export default function registerCompanion(pi) {
  registerBtw(pi);
  registerMcpControls(pi);
  registerSideControls(pi);
  if (!registerManagedDelegation(pi) && "__PIE_DISPATCH__" !== "enabled") registerDelegationSwitch(pi);
  pi.registerCommand("__pie_reload_v1", {
    description: "Internal pie resource reload",
    handler: async (_args, ctx) => {
      if (!ctx.isIdle()) throw new Error("Wait for Pi to become idle before /reload");
      await ctx.reload();
    },
  });
}
