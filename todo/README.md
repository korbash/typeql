# SDK independence

Implemented: project/SDK resolution, local overrides, pinned package metadata,
Rust CLI and test runners, isolated Lua test modules, independent model fixtures,
public bin/typeql launcher, Zed resolution, complete relocatable package layout,
SHA-256 package integrity checks and an independent Tangled workflow.

Remaining release work:

- Run native macOS and Windows acceptance before publishing their packages.
- Verify the Tangled pipeline on its configured spindle.
- Select an explicit redistribution license before advertising an open-source
  release. This migration does not grant additional license rights.
- Publish versioned platform archives after target-host acceptance.

The source repository is self-contained. Private consumers and their history
are not required for any normal SDK build or check.
