import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";

const helper = readFileSync(new URL("../../adapters/e-adapter-pi/src/model_discovery.mjs", import.meta.url), "utf8");
const name = "@earendil-works/pi-coding-agent";
const version = "1.10.0";
const bin = "dist/bundle/cli.js";

function fixtures(t) {
  const cwd = mkdtempSync(join(tmpdir(), "e-pi-discovery-test-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  function file(path, source) {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, source, { mode: 0o755 });
  }
  function sdk(base) {
    const root = join(base, "node_modules", name);
    file(join(root, "package.json"), JSON.stringify({ name, version, bin: { pi: bin }, type: "module" }));
    file(join(root, bin), 'throw new Error("native CLI must not run");');
    file(join(root, "dist/index.js"), `
      export const getAgentDir = () => process.cwd();
      export const ModelRuntime = { create: async options => {
        if (options.allowModelNetwork || options.refreshOnCreate || process.env.PI_OFFLINE !== "1") {
          throw new Error("discovery must stay offline");
        }
        return { getError: () => null, getAvailable: () => [{ provider: "fixture", id: "verified-model" }] };
      }};
    `);
    file(join(root, "dist/core/auth-storage.js"), "export class ReadOnlyAuthStorage {}");
    file(join(root, "dist/core/models-store.js"), "export class InMemoryCodingAgentModelsStore {}");
    return join(root, bin);
  }
  function run(kind, entry) {
    return JSON.parse(execFileSync(process.execPath, [
      "--max-old-space-size=128", "--experimental-import-meta-resolve", "--input-type=module", "-e", helper, "--", kind, entry,
    ], { cwd, encoding: "utf8", timeout: 10_000, env: { ...process.env, PI_OFFLINE: "1", NODE_OPTIONS: "" } }));
  }
  function readable(kind, entry) {
    const reply = run(kind, entry);
    assert.equal(reply.status, "models");
    assert.deepEqual(reply.models.map(({ provider, id }) => [provider, id]), [["fixture", "verified-model"]]);
  }
  return { cwd, file, sdk, readable, run };
}

test("managed POSIX Pi resolves the selected release without running the launcher", { skip: process.platform === "win32" }, t => {
  const { cwd, file, sdk, readable, run } = fixtures(t);
  const agent = join(cwd, "agent");
  const launch = join(agent, "bin/pi");
  const alias = join(cwd, "pi");
  const current = join(agent, "install/current-version");
  const release = join(agent, "install/releases", version);
  const releaseBin = join(release, "node_modules/.bin/pi");
  const cli = sdk(release);
  const launcher = [
    "#!/bin/sh",
    'pi_launcher="$0"',
    'pi_bin_dir=${pi_launcher%/*}',
    'pi_agent_dir=${pi_bin_dir%/*}',
    'pi_current_file=$pi_agent_dir/install/current-version',
    'IFS= read -r pi_current_version < "$pi_current_file" || exit 1',
    'pi_release_dir=$pi_agent_dir/install/releases/$pi_current_version',
    'pi_release_bin=$pi_release_dir/node_modules/.bin/pi',
    'exit 91 # This fixture must never run',
    'exec "$pi_release_bin" "$@"',
    "",
  ].join("\n");
  file(launch, launcher);
  symlinkSync(launch, alias);
  file(current, `${version}\n`);
  mkdirSync(dirname(releaseBin), { recursive: true });
  symlinkSync(cli, releaseBin);
  readable("launcher", alias);

  for (const invalidVersion of ["..", "../other", `${version}\nextra`, "1.10.1"]) {
    file(current, `${invalidVersion}\n`);
    assert.equal(run("launcher", alias).status, "unsupported", invalidVersion);
  }
  file(current, `${version}\n`);
  file(launch, launcher.replace('exec "$pi_release_bin" "$@"', 'exec /usr/bin/false'));
  assert.equal(run("launcher", alias).status, "unsupported");
  file(launch, launcher);
  rmSync(releaseBin);
  symlinkSync(sdk(join(cwd, "unrelated")), releaseBin);
  assert.equal(run("launcher", alias).status, "unsupported");
});

test("Pi discovery still accepts the direct entry and Windows npm and managed shims", t => {
  const { cwd, file, sdk, readable } = fixtures(t);
  const npm = join(cwd, "npm");
  const npmShim = join(npm, "pi.cmd");
  const cli = sdk(npm);
  readable("entry", cli);
  file(npmShim, `%dp0%\\node_modules\\${name.replaceAll("/", "\\")}\\${bin.replaceAll("/", "\\")}\" %*`);
  readable("launcher", npmShim);

  const managed = join(cwd, "managed");
  const managedShim = join(managed, "bin/pi.cmd");
  sdk(join(managed, "install/releases", version));
  file(join(managed, "install/current-version"), `${version}\n`);
  file(join(managed, "bin/pi-launcher.js"), `const name = "${name}", current = "current-version";`);
  file(managedShim, '"%~dp0pi-launcher.js" %*');
  readable("launcher", managedShim);
});
