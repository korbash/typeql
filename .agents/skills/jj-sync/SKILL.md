---
name: jj-sync
description: Submit completed TypeQL changes to the server merge queue and monitor integration, preserving outstanding leases and reporting gate failures.
---

# Integrate through the server queue

Read AGENTS.md and the [workspace skill](../jj-workspace/SKILL.md). Inspect saved
commit IDs and current main without capturing another writer's live files.
If the result is already integrated, report it without a new submission.
For explicitly authorized destinations other than protected main, use ordinary
leased dedicated tools; do not change the configured gate destination from a tool.

Complete edits in your assigned leased workspace. Local checks are optional;
cargo check of affected crates is recommended. Stop all processes and call
workspace_unlock with a final message and checks_complete=true. Keep its full
saved_commit for the handoff; never invent executor IDs or manage lease tokens.

Call submit(repo, revision=saved_commit, message=description). It returns a
ticket immediately. Poll submit_status(ticket, wait_seconds <= 30) to terminal:

- queued/running: keep waiting; do not launch a second agent to integrate.
- merged: report the new main commit, gate result and any flaky tests.
- failed: report exit code and diagnostics; acquire your own workspace, fix the
  reported result, save/unlock and submit again. Do not resubmit unchanged.
- conflict: resolve in your own leased workspace, preserve both sides' intent,
  then save/unlock and submit again.
- cancelled: report cancellation; submit again only if still requested.

The server rebases onto current main and automatically integrates after gate
success in its permanent copy. If the user explicitly instructs integration
regardless of checks, pass force_reason with that instruction to submit. The
server skips only that ticket's gate and records the reason and caller. FIFO,
conflict checks, current-main checks and lease protection still apply. Never infer
force permission from an ordinary request to merge or from a failing test.

The equivalent bookmark_set(repo, name="main", revision=saved_commit,
force_reason=instruction) enters the same server queue without an active lease;
it returns a ticket/status and may wait up to 30 seconds for completion. It can
also be used by a client that already has bookmark_set but lacks the new submit
tool name, when the user has explicitly authorized force. A queued/running response
still requires monitoring; it is not proof of integration. Normal bookmark_set,
run, undo and history rewrites cannot bypass the queue. For ordinary submissions,
a client missing submit needs an integration refresh/new conversation. Do not
invoke shell jj, invent identity metadata or create another backend.

Full check and zed-check are required before installing matching SDK artifacts;
source hashes must match integrated sources. Installation and publishing are
separate actions requiring their existing authorization. No push to GitHub.

Other repositories need their own gate configuration. In particular,
starpets-data-model has no submit gate configured and retains its existing
integration workflow. Do not assume the TypeQL setting applies to consumers.
