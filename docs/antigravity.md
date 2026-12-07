# Google Antigravity CLI

Craft Anything can start the installed Google Antigravity CLI through its documented ACP v1
server: `agy acp`. This uses Antigravity's own sign-in and quota. It is separate from the
Gemini API, Google Cloud pay-as-you-go, and the legacy `agy -p` runner.

## Install and sign in

1. Install Antigravity CLI from Google's official [CLI getting-started guide](https://antigravity.google/docs/cli-getting-started).
   The official installer commands are:

   macOS / Linux:
   ```sh
   curl -fsSL https://antigravity.google/cli/install.sh | bash
   ```

   Windows PowerShell:
   ```powershell
   irm https://antigravity.google/cli/install.ps1 | iex
   ```

2. Use Antigravity CLI **v1.5.0 or later** (ACP support was added in v1.5.0), and confirm the
   installed build exposes the command:
   ```sh
   agy acp --help
   ```
   The documented ACP command is `agy acp`, speaking ACP v1 over stdio.

3. Sign in inside Antigravity CLI with a **personal Google Account**. Run `agy` and complete
   the Google sign-in, or run `agy acp --login` in a terminal. Craft does not read Antigravity
   credential files, inspect tokens, send credentials to another service, or need an API key.

4. In Craft Anything, open **Settings → AI**, detect or add **Antigravity**, and use the detected
   program `agy`. Choose it for **Build with this**. Keep it on the local computer; ACP is
   deliberately not routed over Craft's SSH-agent path.

The equivalent backend entry is:

```toml
[[ai.backends]]
name = "Antigravity"
kind = "agent_cli"
model = "antigravity"
enabled = true
```

Do not add extra CLI arguments. Craft rejects backend `args` for this adapter so that flags
cannot silently change the permission policy or transport.

## Free Individual plan and quota

Google lists the **For Individuals** plan at **$0/month**. It includes a baseline agent quota
that refreshes weekly; that quota is limited, shared according to Google's quota/model rules,
and is not unlimited. Availability and limits can change with the account, model, and region.

Use a personal Google Account and select its Individual/free account authentication in
Antigravity. Confirm the CLI shows the signed-in personal account, not the Gemini API key
provider or a Google Cloud project. Google Workspace subscriptions and Google Cloud / Gemini
Enterprise or pay-as-you-go billing are different account and billing paths; Craft does not
configure them and this guide does not treat them as the free Individual plan. Craft cannot
inspect the CLI's saved account identity or prove which Google plan is signed in, so the
account/plan still needs to be checked in Antigravity.

To inspect quota, use `agy usage` on Antigravity CLI v1.5.22 or later. In earlier versions,
open `agy` and run `/usage` (or `/quota`). The shell `agy usage` command is not available
when the CLI is signed in with a Gemini API key. Craft does not query quota or change plans.

Official references:
- [Antigravity pricing](https://antigravity.google/pricing)
- [CLI installation and getting started](https://antigravity.google/docs/cli-getting-started)
- [Authentication](https://antigravity.google/docs/install/)
- [Quota usage](https://antigravity.google/docs/cli/commands/usage/)

## Models and thinking

Craft asks the active ACP session for its available models and session configuration options.
It does not maintain a hard-coded model list or a fixed list of Antigravity thinking levels.
The server's `thinking_level` options are shown through Craft's shared thinking selector;
Google's `Extra` value is represented internally by Craft's shared `Xhigh` value and mapped
back to `extra` when Craft updates the ACP session.

The model selection is applied through ACP session configuration, not through `--model` flags.
When a saved model or thinking choice is no longer advertised by the signed-in account, Craft
refuses that stale selection rather than silently substituting a different model or level.

## Sessions, MCP and approvals

Craft uses the existing ACP v1 conversation implementation:

- It starts `agy acp` over stdio, initializes ACP, and opens or loads a session.
- When the ACP server advertises session loading, Craft can load the saved session; both
  `session/new` and `session/load` use the existing `mcpServers` payload.
- Craft attaches its own MCP server to the ACP session. The unit-level route test checks that
  the Antigravity adapter supplies Craft's MCP command to this shared path.
- ACP permission requests use Craft's existing approval machinery. Allow and Deny responses,
  pending-request cancellation, and session cancellation are covered by the shared ACP protocol
  tests; this does not by itself prove Antigravity's live permission behavior.

**Use Deep Build only.** Analysis, questions and Craft Clean room modes are refused for this
adapter. A different CLI's sandbox is not proof of the isolation Craft's Clean room promises.

Antigravity's own permission settings still apply. Keep its agent mode at `default` and
`toolPermission` at `request-review`; review existing permission rules and remove broad
`allow` rules for writes, commands, web and MCP if you expect those actions to ask. Google
documents that actions already allowed or denied by the user's rules do not generate a new
permission prompt. Craft can only apply its approval policy to operations Antigravity actually
sends through ACP `session/request_permission`. Do not use `--dangerously-skip-permissions`,
`always-proceed`, or an auto-approve rule with this integration. The API-key/ADC/custom-endpoint
environment selectors are removed from the child process, but Craft does not inspect or rewrite
Antigravity's local settings or saved account; the user must keep its account authentication
set to the personal Google Account path.

Craft does not pass `--sandbox` and does not claim that flag is a complete operating-system
Clean room. It also does not create an `--ide-mcp-port` bridge. If a live run shows that
Antigravity rejects the standard ACP `mcpServers` entry, the MCP gate is not passed and this
integration must remain unaccepted rather than introducing an unproven bridge.

## Verification status

The automated tests cover the Craft-side adapter selection, session configuration mapping and
shared ACP protocol behavior. They are not a substitute for a live Antigravity CLI run.

**Not yet live-verified:** Google sign-in with a personal Individual account, Antigravity's
acceptance and invocation of Craft's MCP tools, real Allow/Deny prompts, cancellation while a
permission request is pending, session restoration against a real CLI, and before/after quota
usage. Do not describe those checks as passed until they are run with an authenticated
Individual account.
