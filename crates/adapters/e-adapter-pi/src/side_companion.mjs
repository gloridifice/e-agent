import { Worker } from "node:worker_threads";
import { mkdtemp, rm } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { getPackageDir } from "@earendil-works/pi-coding-agent";

const COMMAND = "__pie_side_v1";
const STATUS = "pie-side-v1";
const MAX_CHOICES = 512;
const PREPARATION_TIMEOUT_MS = 60_000;

function text(message) {
  return typeof message.content === "string" ? message.content :
    (message.content ?? []).filter((part) => part.type === "text").map((part) => part.text).join("");
}

async function prepare(request, workers) {
  const worker = new Worker(new URL("./pie-side-helper.mjs", import.meta.url), {
    workerData: { request, packageRoot: getPackageDir() },
    resourceLimits: { maxOldGenerationSizeMb: 256 },
    stdout: true, stderr: true,
  });
  workers.add(worker);
  worker.stdout.resume();
  worker.stderr.resume();
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      let phase = "starting the worker";
      timer = setTimeout(() => reject(new Error(`Side session preparation timed out while ${phase} (60s)`)), PREPARATION_TIMEOUT_MS);
      worker.on("message", (result) => {
        if (result.phase) { phase = result.phase; return; }
        if (result.error) reject(new Error(result.error));
        else resolve(result);
      });
      worker.once("error", reject);
      worker.once("exit", () => reject(new Error("Side session worker stopped before returning a result")));
    });
  } finally {
    clearTimeout(timer);
    await worker.terminate();
    workers.delete(worker);
  }
}

export default function registerSideControls(pi) {
  let pending = null;
  const workers = new Set();
  const artifacts = new Map();
  const discard = async (id) => {
    const directory = artifacts.get(id);
    if (directory) { await rm(directory, { recursive: true, force: true }); artifacts.delete(id); }
  };
  pi.on("session_shutdown", async () => {
    await Promise.all([...workers].map((worker) => worker.terminate()));
    workers.clear();
    await Promise.all([...artifacts.keys()].map(discard));
  });
  pi.registerCommand(COMMAND, {
    description: "Internal pie side session preparation",
    handler: async (args, ctx) => {
      let id;
      const sourceId = ctx.sessionManager.getSessionId();
      const publish = (value) => ctx.ui.setStatus(STATUS, JSON.stringify({ protocol: 1, id, sourceId, ...value }));
      try {
        const request = JSON.parse(args);
        id = request.id;
        if (request.kind === "cancel") {
          if (pending?.id === request.target) {
            pending.controller.abort();
            await Promise.all([...workers].map((worker) => worker.terminate()));
          }
          await discard(request.target);
          return;
        }
        if (typeof id !== "string" || id.length > 128 || !["new", "clone", "fork", "fork-latest", "clone-head", "fork-anchor"].includes(request.kind)) {
          throw new Error("Invalid side session request");
        }
        if (pending) throw new Error("A side session is already being prepared");
        const operation = { id, controller: new AbortController() };
        pending = operation;
        let offered = false;
        try {
          await Promise.all([...artifacts.keys()].map(discard));
          const manager = ctx.sessionManager;
          const source = manager.getSessionFile();
          const cwd = ctx.cwd;
          const directory = manager.getSessionDir();
          const model = ctx.model ? { provider: ctx.model.provider, model: ctx.model.id, effort: pi.getThinkingLevel() } : undefined;
          let leaf = null;
          let editor = "";
          if (request.kind !== "new") {
            const branch = manager.getBranch();
            if (branch.length > 100000) throw new Error("Session is too large to prepare a side snapshot");
            if (request.kind === "clone" || request.kind === "clone-head") {
              // Only a completed assistant response or compaction is a continuation checkpoint.
              for (const entry of branch) {
                if (entry.type === "compaction" || (entry.type === "message" && entry.message.role === "assistant" &&
                    entry.message.stopReason === "stop" && !entry.message.content.some((part) => part.type === "toolCall"))) leaf = entry.id;
              }
              if (request.kind === "clone-head") {
                const head = branch.findLast((entry) => ["message", "custom_message", "compaction", "branch_summary"].includes(entry.type));
                if (!source || !leaf || leaf !== head?.id) { publish({ outcome: "unavailable" }); return; }
              }
            } else {
              const isUser = (entry) => entry.type === "message" && entry.message.role === "user";
              let entry;
              if (request.kind === "fork-anchor") {
                const matches = branch.filter((entry) => isUser(entry) && entry.message.timestamp === request.before);
                if (!source || matches.length !== 1 || !matches[0].parentId) { publish({ outcome: "unavailable" }); return; }
                entry = matches[0];
              } else if (request.kind === "fork-latest") {
                entry = branch.findLast(isUser);
                if (!entry) throw new Error("No user messages are available to fork");
              } else {
                const choices = branch.filter(isUser).slice(-MAX_CHOICES).reverse();
                if (!choices.length) throw new Error("No user messages are available to fork");
                const labels = choices.map((entry) => `${entry.id}  ${text(entry.message).replace(/\s+/g, " ").slice(0, 120)}`);
                publish({ outcome: "selecting" });
                const selected = await ctx.ui.select(`pie-side-choice:${id}`, labels, { signal: operation.controller.signal });
                if (selected === undefined) { publish({ outcome: "cancelled" }); return; }
                entry = choices[labels.indexOf(selected)];
                if (!entry) throw new Error("Invalid fork selection");
              }
              leaf = entry.parentId;
              editor = text(entry.message);
              if (Buffer.byteLength(editor) > 256 * 1024) throw new Error("Selected user message is too large for the side editor");
            }
          }
          if (manager.getSessionId() !== sourceId) throw new Error("The source session changed during side preparation");
          const parent = request.kind === "new" ? undefined : source;
          publish({ outcome: "preparing" });
          const scratch = await mkdtemp(join(dirname(fileURLToPath(import.meta.url)), "side-"));
          artifacts.set(id, scratch);
          if (operation.controller.signal.aborted) { publish({ outcome: "cancelled" }); return; }
          const result = await prepare({ source, sourceId, cwd, directory: scratch, leaf, parent }, workers);
          if (operation.controller.signal.aborted || manager.getSessionId() !== sourceId) { publish({ outcome: "cancelled" }); return; }
          if (!result.persisted) await discard(id);
          publish({ outcome: "ready", ...result, directory, cwd, model, editor, parent });
          offered = true;
        } finally {
          if (!offered) {
            await Promise.all([...workers].map((worker) => worker.terminate()));
            await discard(id);
          }
          if (pending === operation) pending = null;
        }
      } catch (error) { publish({ outcome: "error", message: error instanceof Error ? error.message : "Side session preparation failed" }); }
    },
  });
}
