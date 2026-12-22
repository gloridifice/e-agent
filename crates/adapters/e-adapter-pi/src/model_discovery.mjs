import { accessSync, closeSync, constants, fstatSync, openSync, readSync, realpathSync, statSync } from "node:fs";
import { basename, dirname, join, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const PACKAGE = "@earendil-works/pi-coding-agent";
const MAX_MODELS = 2048;
const MAX_FRAME = 1024 * 1024;

function readText(path, limit) {
  const fd = openSync(path, "r");
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > limit) throw new Error("unsupported file");
    const bytes = Buffer.alloc(stat.size + 1);
    const length = readSync(fd, bytes, 0, bytes.length, null);
    if (length > stat.size) throw new Error("file changed during read");
    return bytes.toString("utf8", 0, length);
  } finally {
    closeSync(fd);
  }
}

function manifest(root, version) {
  const data = JSON.parse(readText(join(root, "package.json"), 64 * 1024).replace(/^\uFEFF/, ""));
  if (data.name !== PACKAGE || (version !== undefined && data.version !== version)) throw new Error("not Pi");
  const bin = typeof data.bin === "string" ? data.bin : data.bin?.pi;
  if (typeof bin !== "string" || !bin || !statSync(resolve(root, bin)).isFile()) throw new Error("missing Pi entry");
  return bin;
}

const validRelease = version => /^[0-9A-Za-z._+-]+$/.test(version) && version !== "." && version !== "..";

function rootForManagedPosix(path, shim) {
  const dir = dirname(path);
  const lines = shim.split("\n");
  if (basename(path) !== "pi" || basename(dir) !== "bin" || lines[0] !== "#!/bin/sh" ||
      !shim.trimEnd().endsWith('\nexec "$pi_release_bin" "$@"') || ![
        'pi_bin_dir=${pi_launcher%/*}',
        'pi_agent_dir=${pi_bin_dir%/*}',
        'pi_current_file=$pi_agent_dir/install/current-version',
        'pi_release_dir=$pi_agent_dir/install/releases/$pi_current_version',
        'pi_release_bin=$pi_release_dir/node_modules/.bin/pi',
      ].every(line => lines.includes(line))) return;

  // The shim identifies a layout; no value or command from it is followed.
  const install = join(dirname(dir), "install");
  const [version, end, extra] = readText(join(install, "current-version"), 256).split("\n");
  if (!validRelease(version) || end !== "" || extra !== undefined) throw new Error("invalid managed release");
  const modules = join(install, "releases", version, "node_modules");
  const root = join(modules, PACKAGE);
  if (realpathSync(root) !== root) throw new Error("redirected managed release");
  const bin = realpathSync(resolve(root, manifest(root, version)));
  const entry = join(modules, ".bin", "pi");
  if (!bin.startsWith(root + sep) || realpathSync(entry) !== bin) throw new Error("unrecognized managed entry");
  accessSync(entry, constants.X_OK);
  return root;
}

function rootForEntry(entry) {
  const path = realpathSync(entry);
  for (let root = dirname(path); root !== dirname(root); root = dirname(root)) {
    try {
      if (realpathSync(resolve(root, manifest(root))) === path) return root;
    } catch {
      // The native entry can be nested beneath dist/.
    }
  }
  throw new Error("unrecognized Pi entry");
}

function rootForLauncher(entry) {
  try {
    return rootForEntry(entry);
  } catch {
    // A managed or npm installation can expose a text shim.
  }
  const path = realpathSync(entry);
  const dir = dirname(path);
  const text = readText(path, 32 * 1024);
  if (process.platform !== "win32") {
    const root = rootForManagedPosix(path, text);
    if (root) return root;
  }
  const shim = text.replaceAll("\\", "/");
  if (/(?:%~dp0|\$basedir\/)pi-launcher\.js["\s]/.test(shim)) {
    const launcher = readText(join(dir, "pi-launcher.js"), 32 * 1024);
    if (!launcher.includes(`"${PACKAGE}"`) || !launcher.includes('"current-version"')) {
      throw new Error("unrecognized managed launcher");
    }
    const install = join(dir, "..", "install");
    const version = readText(join(install, "current-version"), 256).trim();
    if (!validRelease(version)) {
      throw new Error("invalid managed release");
    }
    const root = join(install, "releases", version, "node_modules", PACKAGE);
    manifest(root);
    return root;
  }
  const match = shim.match(/(?:%dp0%|\$basedir)\/(\.\.\/)?node_modules\/@earendil-works\/pi-coding-agent\/([^"\s]+)/);
  if (match) {
    const root = join(dir, match[1] ?? "", "node_modules", PACKAGE);
    if (resolve(root, match[2]) === resolve(root, manifest(root))) return root;
  }
  throw new Error("unrecognized Pi launcher");
}

async function modelDefault(sdk, root, dir) {
  try {
    const { DEFAULT_THINKING_LEVEL } = await import(pathToFileURL(join(root, "dist/core/defaults.js")).href);
    const { clampThinkingLevel } = await import(import.meta.resolve(
      "@earendil-works/pi-ai/compat", pathToFileURL(join(root, "dist/index.js")).href,
    ));
    const cwd = process.cwd();
    const trust = new sdk.ProjectTrustStore(dir);
    try {
      const stat = statSync(trust.trustPath);
      if (!stat.isFile() || stat.size > MAX_FRAME) return () => undefined;
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    const projectTrusted = trust.get(cwd) ?? !sdk.hasTrustRequiringProjectResources(cwd);
    const settings = sdk.SettingsManager.fromStorage({
      withLock(scope, read) {
        const settingsDir = scope === "global" ? dir : join(cwd, sdk.CONFIG_DIR_NAME);
        let contents;
        try {
          contents = readText(join(settingsDir, "settings.json"), MAX_FRAME).replace(/^\uFEFF/, "");
        } catch (error) {
          if (error.code !== "ENOENT") throw error;
        }
        read(contents);
      },
    }, { projectTrusted });
    const fallback = settings.getDefaultThinkingLevel() ?? DEFAULT_THINKING_LEVEL;
    return model => clampThinkingLevel(model, settings.getModelThinkingLevel(model.provider, model.id) ?? fallback);
  } catch {
    return () => undefined;
  }
}

async function discover(kind, entry) {
  let sdk, root, ReadOnlyAuthStorage, InMemoryCodingAgentModelsStore;
  try {
    root = kind === "entry" ? rootForEntry(entry) : rootForLauncher(entry);
    const load = relative => import(pathToFileURL(join(root, "dist", relative)).href);
    sdk = await load("index.js");
    ({ ReadOnlyAuthStorage } = await load("core/auth-storage.js"));
    ({ InMemoryCodingAgentModelsStore } = await load("core/models-store.js"));
    if (!sdk.ModelRuntime?.create || !ReadOnlyAuthStorage || !InMemoryCodingAgentModelsStore) {
      return { status: "unsupported" };
    }
  } catch {
    return { status: "unsupported" };
  }

  const dir = sdk.getAgentDir();
  const authPath = join(dir, "auth.json");
  const modelsPath = join(dir, "models.json");
  try {
    for (const path of [authPath, modelsPath]) {
      try {
        const stat = statSync(path);
        if (!stat.isFile()) return { status: "invalid_config" };
        if (stat.size > 4 * MAX_FRAME) return { status: "too_large" };
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
    }
    const runtime = await sdk.ModelRuntime.create({
      credentials: new ReadOnlyAuthStorage(authPath),
      modelsPath,
      modelsStore: new InMemoryCodingAgentModelsStore(),
      allowModelNetwork: false,
      refreshOnCreate: false,
    });
    const models = await runtime.getAvailable();
    if (runtime.getError()) return { status: "invalid_config" };
    if (!models.length) return { status: "no_models" };
    if (models.length > MAX_MODELS) return { status: "too_large" };
    const seen = new Set();
    const validId = value => typeof value === "string" && value.trim() === value &&
      value.length > 0 && value.length <= 1024 && !/[\u0000-\u001f\u007f-\u009f]/u.test(value);
    const defaultEffortFor = await modelDefault(sdk, root, dir);
    const result = [];
    for (const model of models) {
      const { provider, id, contextWindow, reasoning } = model;
      if (!validId(provider) || !validId(id)) return { status: "invalid_config" };
      const key = `${provider}\0${id}`;
      if (seen.has(key)) return { status: "invalid_config" };
      seen.add(key);
      const map = model.thinkingLevelMap;
      const thinkingLevelMap = map && Object.fromEntries(
        ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
          .filter(level => Object.hasOwn(map, level))
          .map(level => [level, map[level] === null ? null : true]),
      );
      const name = validId(model.name) ? model.name : id;
      const defaultEffort = reasoning ? defaultEffortFor(model) : undefined;
      result.push({ provider, id, name, contextWindow, reasoning, thinkingLevelMap, defaultEffort });
    }
    return { status: "models", models: result };
  } catch {
    return { status: "invalid_config" };
  }
}

const [kind, entry] = process.argv.slice(1);
const reply = JSON.stringify(await discover(kind, entry));
process.stdout.write(Buffer.byteLength(reply) <= MAX_FRAME ? reply : '{"status":"too_large"}');
