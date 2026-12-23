import registerBtw from "./pie-btw-companion.mjs";
import registerMcpControls from "./pie-mcp-companion.mjs";
import registerSideControls from "./pie-side-companion.mjs";
import { registerManagedDelegation } from "./pie-subagents.mjs";

export default function registerCompanion(pi) {
  registerBtw(pi);
  registerMcpControls(pi);
  registerSideControls(pi);
  registerManagedDelegation(pi);
  pi.registerCommand("__pie_reload_v1", {
    description: "Internal pie resource reload",
    handler: async (_args, ctx) => {
      if (!ctx.isIdle()) throw new Error("Wait for Pi to become idle before /reload");
      await ctx.reload();
    },
  });
}
