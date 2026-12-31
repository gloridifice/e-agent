import { AsyncLocalStorage } from "node:async_hooks";
import { readFile } from "node:fs/promises";
import { request } from "node:http";
import { setTimeout as delay } from "node:timers/promises";
import registerSharedSteering from "./pie-steering-companion.mjs";

// Survive a companion reload without exporting the capability to subprocesses.
const bridgeKey = Symbol.for("pie.app-task-bridge");
if (process.env.EAGENT_APP_BRIDGE_URL && process.env.EAGENT_APP_BRIDGE_TOKEN) {
  globalThis[bridgeKey] = Object.freeze({
    url: process.env.EAGENT_APP_BRIDGE_URL, token: process.env.EAGENT_APP_BRIDGE_TOKEN,
    scope: process.env.EAGENT_APP_BRIDGE_SCOPE, tools: process.env.EAGENT_APP_BRIDGE_TOOLS,
  });
}
delete process.env.EAGENT_APP_BRIDGE_URL;
delete process.env.EAGENT_APP_BRIDGE_TOKEN;
delete process.env.EAGENT_APP_BRIDGE_SCOPE;
delete process.env.EAGENT_APP_BRIDGE_TOOLS;
const { url: bridgeUrl, token: bridgeToken, scope: bridgeScope, tools: bridgeTools } = globalThis[bridgeKey] ?? {};
const sharedParent = bridgeScope === "shared-parent";
const dispatchTag = "__PIE_DISPATCH_TAG__";
const backgroundKey = Symbol.for("pie.background-command");
const background = dispatchTag ? (globalThis[backgroundKey] ??= new AsyncLocalStorage()) : undefined;
const sessionKey = (ctx) => ctx.sessionManager.getSessionFile() ?? ctx.sessionManager.getSessionId();

function bridgeCall(action, sessionId, args, signal) {
  const body = JSON.stringify({ ...args, action, session_id: sessionId });
  return new Promise((resolve, reject) => {
    const req = request(bridgeUrl, { method: "POST", agent: false, signal, headers: {
      Authorization: `Bearer ${bridgeToken}`, "Content-Type": "application/json",
      "Content-Length": Buffer.byteLength(body),
    } }, (res) => {
      let size = 0;
      const chunks = [];
      res.on("error", reject);
      res.on("data", (chunk) => {
        size += chunk.length;
        if (size > 128 * 1024) res.destroy(new Error("Application bridge response too large."));
        else chunks.push(chunk);
      });
      res.on("end", () => {
        try {
          const value = JSON.parse(Buffer.concat(chunks).toString("utf8"));
          if (res.statusCode !== 200) {
            const error = new Error(value.error || "Application bridge rejected the request.");
            if (res.statusCode === 403) error.code = value.code;
            throw error;
          }
          resolve(value);
        } catch (error) { reject(error); }
      });
    });
    req.on("error", reject);
    req.end(body);
  });
}

async function runCommand(ctx, owner, task_id, call, args, stop) {
  const watch = new AbortController();
  const cancel = new AbortController();
  const signal = AbortSignal.any([stop, cancel.signal]);
  void bridgeCall("command_watch", owner, { task_id }, watch.signal).then(() => cancel.abort(), () => cancel.abort());
  try {
    let output, exit_code, writing;
    let lastUpdate = -Infinity;
    const onUpdate = partial => {
      const text = partial.content?.[0]?.text;
      if (!text || writing || performance.now() - lastUpdate < 1000) return;
      lastUpdate = performance.now();
      writing = bridgeCall("command_output", owner, { task_id, output: text.slice(-8192), finished: false, replace: true }, AbortSignal.any([stop, AbortSignal.timeout(2000)]))
        .catch(() => {}).finally(() => { writing = undefined; });
    };
    try {
      const cwd = args.cwd?.replaceAll("'", "'\\''");
      const command = cwd ? `cd -- '${cwd}' || exit $?\n${args.command}` : args.command;
      const execute = () => ctx.executeTool("bash", { command, timeout: args.timeout ?? 3600 }, { signal, onUpdate });
      const identity = { session: ctx.sessionManager.getSessionId(), task_id, call };
      const mark = (phase) => ctx.ui.setStatus(`${dispatchTag}-command`, JSON.stringify({ ...identity, phase }));
      let outcome;
      if (background) {
        mark("start");
        try {
          outcome = await background.run({ ...identity, signal }, execute);
        } finally {
          mark("end");
        }
      } else {
        outcome = await execute();
      }
      const { result, isError } = outcome;
      const data = result.structuredContent;
      exit_code = data?.exit_code ?? (isError ? null : 0);
      output = data?.output ?? result.content.map(c => c.text ?? "").join("\n");
      if (data?.truncated) output += `\n[Full output: ${data.full_output_path ?? data.full_output_error ?? "unavailable"}]`;
    } catch (error) {
      output = String(error);
      exit_code = null;
    }
    await writing;
    for (let pos = 0;;) {
      let end = Math.min(output.length, pos + 12000);
      if (end < output.length && /[\uD800-\uDBFF]/.test(output[end - 1])) end--;
      const finished = end === output.length;
      await bridgeCall("command_output", owner, { task_id, output: output.slice(pos, end), replace: pos === 0, finished, exit_code }, AbortSignal.any([stop, AbortSignal.timeout(8000)]));
      if (finished) break;
      pos = end;
    }
  } finally { watch.abort(); }
}

function bridgeExecutor(action, stop) {
  return async (callId, args, signal, _update, ctx) => {
    if (action === "command" && (typeof ctx.executeTool !== "function" || !ctx.tools.some(t => t.name === "bash"))) throw new Error("Native nested Bash unavailable.");
    const rawRead = (action === "history_read" && ["arguments", "result"].includes(args.field)) || (action === "session_read" && ["arguments", "result"].includes(args.read?.field));
    const deadline = AbortSignal.timeout(action === "spawn_session" ? 90000 : rawRead ? 50000 : action === "delegate_batch" ? 20000 : 8000);
    const combined = AbortSignal.any([stop, deadline, ...(signal ? [signal] : [])]);
    const parameters = ["bot", "memory"].includes(action) ? { request: args, call_id: callId }
      : ["delegate", "delegate_batch", "command", "spawn_session"].includes(action) ? { ...args, call_id: callId } : args;
    const owner = sessionKey(ctx);
    for (let attempt = 0;; attempt++) {
      try {
        const result = await bridgeCall(action, owner, parameters, combined);
        if (action === "command" && result.execute) {
          delete result.execute;
          void runCommand(ctx, owner, result.task_id, callId, args, stop).catch(error => {
            if (!stop.aborted) ctx.ui.notify(`Background command unconfirmed: ${error.message}`, "error");
          });
        }
        return { content: [{ type: "text", text: JSON.stringify(result) }] };
      } catch (error) {
        // Bot calls wait inside the actor, fenced to the original operation. Never replay them here.
        if (action === "bot" || error.code !== "parent_run_pending" || attempt === 20 || sessionKey(ctx) !== owner) throw error;
        await delay(25, undefined, { signal: combined });
      }
    }
  };
}

async function resolveModelAlias(_call, { letter }, signal, _update, ctx) {
  if (signal?.aborted) throw new Error("Model alias lookup is disabled or interrupted.");
  const path = process.env.EAGENT_MODEL_ALIASES_FILE;
  if (!path) throw new Error("Model aliases are unavailable.");
  if (sharedParent) {
    const deadline = AbortSignal.timeout(8000);
    const combined = signal ? AbortSignal.any([signal, deadline]) : deadline;
    await bridgeCall("refresh_aliases", sessionKey(ctx), {}, combined);
  }
  const aliases = JSON.parse(await readFile(path, { encoding: "utf8", signal }));
  const alias = aliases.find((entry) => entry.letter === letter);
  if (!alias?.agent) throw new Error(`No model is marked '${letter}'.`);
  const model = `${alias.provider}/${alias.model}`;
  if (alias.agent === "pi" && !ctx.modelRegistry.getAvailable().some((m) => m.provider === alias.provider && m.id === alias.model)) {
    throw new Error(`The model marked '${letter}' (${model}) is unavailable.`);
  }
  return { content: [{ type: "text", text: JSON.stringify({ agent: alias.agent, model, thinking: alias.thinking }) }] };
}

export function registerManagedDelegation(pi) {
  if (!/^http:\/\/127\.0\.0\.1:[0-9]{1,5}\/tasks$/.test(bridgeUrl ?? "") || !/^[a-f0-9]{64}$/.test(bridgeToken ?? "")) return false;
  const stop = new AbortController();
  const customType = "pie-app-task-result";
  let inFlight, retry;
  for (const { action, name, description, parameters } of JSON.parse(bridgeTools)) {
    const alias = action === "resolve_model_alias";
    pi.registerTool({
      name, label: alias ? "Resolve model alias" : name, description, parameters, exposure: "direct",
      execute: alias ? resolveModelAlias : bridgeExecutor(action, stop.signal),
    });
  }

  const receive = async (ctx, owner) => {
    const current = () => !stop.signal.aborted && sessionKey(ctx) === owner;
    if (!current()) return;
    let delivery;
    try {
      delivery = await bridgeCall("receive", owner, {}, stop.signal);
    } catch {
      if (current()) retry = setTimeout(() => void receive(ctx, owner), 1000).unref();
      return;
    }
    if (!current()) return;
    const { task_id, receipt, content } = delivery;
    if (dispatchTag && (![task_id, receipt].every(id => typeof id === "string" && /^[a-f0-9]{32}$/.test(id)) ||
        typeof content !== "string" || Buffer.byteLength(content) > 96 * 1024)) {
      ctx.ui.notify("Invalid application task delivery. Inspect /tasks.", "error");
      return;
    }
    inFlight = { task_id, receipt };
    const details = dispatchTag ? { ...inFlight, session: ctx.sessionManager.getSessionId() } : inFlight;
    const failed = () => {
      if (!current() || inFlight?.receipt !== receipt) return;
      if (dispatchTag) ctx.ui.setStatus(`${dispatchTag}-callback-failed`, JSON.stringify(details));
      inFlight = undefined;
      ctx.ui.notify("Application task delivery could not be confirmed. Inspect /tasks.", "error");
    };
    try {
      // An idle native custom-message run can compact before before_agent_start.
      if (dispatchTag && ctx.isIdle()) ctx.ui.setStatus(`${dispatchTag}-callback`, JSON.stringify(details));
      const sent = pi.sendMessage({ customType, display: false, details, content },
        { deliverAs: "followUp", triggerTurn: true });
      if (dispatchTag) void Promise.resolve(sent).catch(failed);
    } catch {
      failed();
    }
    // The host releases the next delivery only after settlement or expiry.
    void receive(ctx, owner);
  };
  pi.on("session_start", (_event, ctx) => {
    if (dispatchTag) {
      const session = ctx.sessionManager.getSessionId();
      if (typeof ctx.isProjectTrusted === "function") {
        ctx.ui.setStatus(`${dispatchTag}-trust`, JSON.stringify({ session, trusted: ctx.isProjectTrusted() }));
      }
      ctx.ui.setStatus(`${dispatchTag}-bridge`, session);
    }
    void receive(ctx, sessionKey(ctx));
  });
  if (dispatchTag) pi.on("before_agent_start", (event, ctx) => {
    const details = event.message?.details;
    if (event.messageType === "custom" && event.message.customType === customType && inFlight &&
        details?.task_id === inFlight.task_id && details.receipt === inFlight.receipt &&
        details.session === ctx.sessionManager.getSessionId()) {
      ctx.ui.setStatus(`${dispatchTag}-callback`, JSON.stringify(details));
    }
  });
  pi.on("agent_end", (event, ctx) => {
    const pending = inFlight;
    if (!pending || !(event.messages ?? []).some((m) => m.customType === customType &&
      m.details?.task_id === pending.task_id && m.details?.receipt === pending.receipt)) return;
    inFlight = undefined;
    const owner = sessionKey(ctx);
    void bridgeCall("receipt", owner, pending, AbortSignal.any([stop.signal, AbortSignal.timeout(8000)]))
      .catch(() => { if (!stop.signal.aborted) ctx.ui.notify("Application task receipt could not be confirmed. Inspect /tasks.", "error"); });
  });
  pi.on("session_shutdown", () => { stop.abort(); clearTimeout(retry); inFlight = undefined; });
  if (sharedParent) registerSharedSteering(pi);
  return true;
}
