# DeepSeek Harness (DSH)

Install a DSH CLI with the `acp` profile. The reference version is `@deepseek-ai/dsh@0.2.2-rc.5`; install it according to the native CLI's instructions. With npm, for example:

```sh
npm install -g @deepseek-ai/dsh@0.2.2-rc.5
```

Configure authentication through DSH, outside e. Select DSH in the Desktop or terminal model picker, or start `e --agent dsh`. Desktop lists models configured for the local **ACP** profile, which may differ from the Web profile. Choose a model and, if offered, a separate reasoning effort. If the models are only configured for Web, make them available to ACP in DSH itself, then retry discovery. Desktop starts a temporary ACP session to discover plugin models before the first send. It sends no prompt and discards the session. The temporary profile does not copy native credential files, so account-specific models may still appear only after the first send.

On the first send, e starts `dsh --profile acp` in the workspace and verifies any exact selection before sending the prompt. Use **Native default** to let DSH choose. e preserves native permissions and does not install the CLI, start the Web service, or change your DSH preferences.

If e cannot find the CLI, put `dsh` on the service's PATH or set `EAGENT_DSH_ACP_EXECUTABLE` to the absolute path of the launcher before starting e-server. A new terminal conversation also accepts `--executable <absolute-path>` and `--cwd <directory>`. If initialization fails, confirm your installation includes the `acp` profile and update or reinstall DSH. If a local service is already running, restart it after changing its environment.

See the [runtime contract](../specs/runtime-and-adapters.md#shared-session-ipc) for continuation, managed tasks and interruption, and the [testing guide](testing.md#dsh-compatibility-gate) for isolated CLI checks. No inference endpoint is exercised by installer discovery.
