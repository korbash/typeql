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

Only the server moves main after rebasing onto current main and passing gate in
its permanent integration copy. Never use bookmark_set main, run, undo or history
rewrites to bypass the queue. A client missing submit tools needs an integration
refresh/new conversation; do not invoke shell jj or create another backend.
The emergency bypass is an operator startup setting, not an agent tool.

Full check and zed-check are required before installing matching SDK artifacts;
source hashes must match integrated sources. Installation and publishing are
separate actions requiring their existing authorization. No push to GitHub.

Other repositories need their own gate configuration. In particular,
starpets-data-model has no submit gate configured and retains its existing
integration workflow. Do not assume the TypeQL setting applies to consumers.
