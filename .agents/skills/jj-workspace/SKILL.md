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
The primary checkout is the user's view of `main`: the lock returns a managed
copy started from `main` (an idle one is reused). Use its returned workspace for
every write and test. Revalidate the inspected base, instructions and files. Do not provision a permanent copy per task or use
the historical `jj-workspace-owner` helper. Each child acquires under its own
integration identity; never pass a model-managed lease token.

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
integration-owned identity file). They manage the generation themselves. Missing
or foreign identity blocks the helper. They are coordination, not a filesystem
sandbox: ensure all touched paths belong to your assigned workspace. Do not run
background work through the synchronous exec helper. A crashed activity remains
reserved; inspect its process before ending it.

## Finish

Run the project's required checks and the smallest meaningful checks for the
actual diff. Documentation/skill-only changes need review and skill validation,
not unrelated Rust/Lua/browser builds. Then call `jj.workspace_unlock`:

```json
{"repo":"/absolute/assigned/workspace","message":"Describe completed work","checks_complete":true}
```

Report the saved result and checks. Unlock saves and releases; it does not merge
or publish. An overdue or interrupted task remains reserved. Resume only the same
identity after inspecting work/processes; do not end a foreign activity.

Use `workspace_cleanup` only within authorized cleanup scope. It independently
checks integration into main or an explicitly accepted named destination, local
file contents and idle limits. Legacy quarantine and local data remain protected.
Unlock also releases protection of the task's changes. Another executor holding
a workspace lease may merge, rebase, squash or edit them and move main with the
ordinary MCP tools. Adopted changes are protected until that executor unlocks.
For integration requests use the project `jj-sync` skill; its narrow check policy
still applies. Undo/fetch/push require other repository leases to be released;
generic run requires all other leases coordinated by the backend to be released.
There is no separate operator mode. Other outstanding leases remain protected.
