---
name: jj-workspace
description: Acquire and retain the shared jj MCP workspace lock before editing this project, complete checks, save and release it, and inspect safe cleanup candidates. Use for coding or instruction changes in this repository and its server-managed copies.
---

# Workspace writing phase

Read applicable AGENTS.md. Read-only inspection needs no lease; MCP reads show
saved snapshots. Acquire immediately before editing:

```json
{"repo":"/absolute/project/path","task":"Short task label","expected_seconds":600}
```

Call `jj.workspace_lock`. If busy, use `wait_seconds` up to 30 or `parallel: true`.
The primary checkout follows the user's `development` bookmark. The lock returns
a managed copy based on `development` (an idle one is reused). Use it for
every write and test. Revalidate the inspected base, instructions and files. Do not provision a permanent copy per task or use
the historical `jj-workspace-owner` helper. Each Codex child acquires under its
own integration identity; never pass a model-managed lease token. A Claude Code
session is one executor: its subagents share the session's identity and lease,
work in its leased copy on disjoint files, and leave unlock and submit to the
orchestrator.

Keep the lease until edits, checks, background processes and saving are complete.
Use `describe` to snapshot an authorized checkpoint; read-only status/diff do not
capture live edits. Server refusals are not permission for shell git/jj.

## External tools

Automatic client hooks must bracket writes and process lifetimes. This local
installation also provides explicit helpers for clients without those hooks:

```sh
jj-workspace-activity begin --repo /absolute/assigned/workspace --activity edits
# Perform the file editing tools, within that exact workspace.
jj-workspace-activity end --repo /absolute/assigned/workspace --activity edits
jj-workspace-exec --repo /absolute/assigned/workspace -- command argument
```

The helpers resolve the current executor from explicitly supplied integration
context (native Codex per-executor environment, verified against the lease, or an
integration-owned identity file). Claude Code Bash is identified by
`CLAUDE_CODE_SESSION_ID` (the session's executor `main`), identically in the main
conversation and every subagent; run Claude builds and tests through
`jj-workspace-exec` so unlock waits for them. They manage the generation themselves. Missing
or foreign identity blocks the helper. They are coordination, not a filesystem
sandbox: ensure all touched paths belong to your assigned workspace. Do not run
background work through the synchronous exec helper. A crashed activity remains
reserved; inspect its process before ending it.

## Finish

Compile affected targets and test likely regressions. Review documentation
and validate changed skills. Run a local full gate only on separate user request.
Then call `jj.workspace_unlock`:

```json
{"repo":"/absolute/assigned/workspace","message":"Describe completed work","checks_complete":true}
```

Report the saved result and checks. Unlock saves and releases; it does not merge
or publish. Call submit(repo, revision=saved_commit, force_reason=instruction)
with the exact standing instruction from AGENTS.md. Confirm the configured
destination is development. The [remote PR gate](../../../docs/merge-gate.md#remote-sdk-pr-gate)
runs automatically on the owner's GitHub test merge, including drafts.
Ready PRs can merge on success. Keep the ticket and poll
submit_status(ticket, wait_seconds <= 30) until terminal. Only merged proves
integration into development. On failed/conflict, acquire your own workspace, continue
from the reported result, fix it and submit a new saved result. Do not retry a
known failure unchanged. The equivalent call is
bookmark_set(name="development", revision=saved_commit, force_reason=instruction).
Both use the same server queue without an active task lease and retain FIFO,
conflict and ownership checks. Record the instruction, never infer it from an
ordinary merge request. Only the release PR may advance main after the gate.
If tools are missing, report the client integration problem;
do not create another backend or bypass ownership.

Build and verify a [development package](../../../README.md#local-sdk-store)
only on explicit request for a local build. Other leases and
legacy quarantine remain protected. Resume interrupted workspace transitions
only under the original executor identity after inspecting work and processes.
Cleanup still requires proven integration and preserves local/ignored files;
release alone is not proof. Publishing needs destination-specific authorization.
