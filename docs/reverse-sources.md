# Reverse bindings

`Model:from(source[, builder])` binds a virtual dimension to an explicitly
selected materialized model or finite catalog. The existing single-source form
is unchanged: without a builder, TypeQL attempts automatic recovery; with a
builder, the callback receives that source's physical read and returns a row
model or a field map matching the target contract.

For several sources, use a nonempty map of names to sources and a required
builder:

```lua
Event:from({ old = OldEvents, current = CurrentEvents }, function(reads)
  -- reads.old and reads.current are separate physical reads.
  return tq.one_of {
    restore_old(reads.old),
    restore_current(reads.current),
  }
end)
```

Names are nonempty strings. Each source must be a materialized model or finite
catalog in the target's project. A union of materializations is not itself a
physical source: select its members explicitly. The callback runs once; its
result must recover every required field with a compatible type and nullability.
The binding is registered only after validation succeeds. Each target accepts
one binding. All selected reads can be used in expressions, filters and set
membership within that binding. An unselected physical read or unrelated
virtual model is rejected, even in a filter or membership expression.

`one_of` follows [set semantics and fact identity](../README.md#set-unions-and-fact-identity).
It removes repeated occurrences of the same fact; it does not choose a source
priority or reconcile conflicting metric values. Independent source dimensions
remain distinct even when their raw IDs match. When recovering a common target
identity, include explicit provenance if equal raw IDs denote different facts.

## Complete public example

[examples/reverse_sources.lua](../examples/reverse_sources.lua) constructs one
`Event` with identity `{source, native_id}`, a finite `source` dimension
(`old | current`), `time: Time`, `amount: Number` and
`comment: String | Null`. The physical tables have different column names;
the old table stores hundredths of the amount. Neither table stores `source`.

The core of the builder is:

```lua
local function restore(read, source, id, time, amount)
  local origin = id:literal(source, Source)
  return read:assign {
    id = tq.tuple { source = origin, native_id = id }:as_type(Event),
    source = origin, native_id = id, time = time,
    amount = amount, comment = read.note,
  }:select { 'id', 'source', 'native_id', 'time', 'amount', 'comment' }
end

Event:from({ old = OldEvents, current = CurrentEvents }, function(reads)
  local old, current = reads.old, reads.current
  return tq.one_of {
    restore(old, 'old', old.legacy_id, old.recorded_at, old.units / 100),
    restore(current, 'current', current.event_uuid, current.created_at, current.units),
  }
end)
```

The anchored `literal` supplies a branch constant without a physical column.
`tq.tuple` constructs the named identity; `as_type(Event)` gives it the
target's semantic type after checking representation compatibility.
Thus `('old', '42')` and `('current', '42')` identify different events. Read nullable fields directly;
do not use Lua truthiness to supply defaults. `NULL`, `false`, `0` and `''`
retain their values. Use an anchored `id:literal(nil)` when deliberately
supplying a constant null field.

To apply independent filters, filter each read before restoring it:

```lua
old = old:filter(old.units:gte(100))
current = current:filter(current.units:lte(5))
```

## Current records with archive fallback

Select both tables, then explicitly exclude overlapping archive IDs:

```lua
Event:from({ archive = ArchiveEvents, current = CurrentEvents }, function(reads)
  local current = reads.current
  local archive = reads.archive
  archive = archive:filter(archive.legacy_id:isin(current.event_uuid):not_())
  return tq.one_of {
    restore(current, 'current', current.event_uuid, current.created_at, current.units),
    restore(archive, 'old', archive.legacy_id, archive.recorded_at, archive.units / 100),
  }
end)
```

This retains all current rows plus archive rows whose non-null ID is absent
from the selected current read. The example uses non-null string IDs. The
membership expression supplies the priority; selecting multiple sources alone
does not imply it. If priority should consider only filtered current rows,
filter `current` before constructing membership.

## Running and inspecting

From the SDK checkout after building:

```sh
bin/typeql --run examples/reverse_sources.lua
bin/typeql-check spec.sql_suite reverse_sources
bin/typeql-check spec.sql_suite reverse_sources_filtered
bin/typeql-check spec.sql_suite reverse_sources_archive
```

The example returns `{project, Event, tables}`. Use
`tq.compile_sql(example.Event)` to compile it without connecting to a database.
The SQL fixtures seed fictional rows and execute assertions, including duplicate
IDs, duplicate rows, independent filters, archive priority and missing values.
`Event:reverse_binding().from` and `project:reverse_bindings()` expose the named
selection as a map of engine model handles; the single-source form still exposes
its original source handle. Returned selection maps are defensive copies.
