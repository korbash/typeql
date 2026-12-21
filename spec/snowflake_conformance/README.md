# Snowflake conformance

This suite checks analytical queries on a real Snowflake connection. The
[runner](../../tools/typeql-dev/src/snowflake.rs) creates a temporary
consumer, runs `typeql check`, compiles each saved model with Explorer
and executes the matching generation. It compares column names and the
multiset of rows with [cases.json](cases.json), including exact numeric
values and nanosecond-precision instants. Case entries can supply
`parameters`, reuse a `model` or select `match_columns_by_name`.
[Refresh publication and recovery](../../docs/materialization-refresh-snowflake.md)
have separate acceptance criteria.

## Run from the source checkout

[Build the SDK and Explorer assets](../../README.md#build-from-source)
from the revision under test. The runner uses that checkout's `bin/typeql`,
`bin/typeql-check`, models and `curl` on `PATH`. Export `SNOWFLAKE_ACCOUNT`,
`SNOWFLAKE_USER`, `SNOWFLAKE_DATABASE` and `SNOWFLAKE_PRIVATE_KEY` to the
calling process. Keep credentials outside the SDK and its fixtures.

Replace `REVISION` with the full lowercase 40-character commit ID. Omit
the argument only when `bin/typeql --sdk-revision` prints an embedded
revision. An explicit revision must match the embedded one when present.
An unversioned development build relies on the caller to identify the
exact sources. The standalone SDK package omits the runner and fixtures.

```sh
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- snowflake REVISION
```

Append exact case names for a subset, for example

```sh
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- snowflake REVISION 07b_native_timestamp 51_year_to_number
```

The runner appends results and failures to
`target/snowflake-conformance/REVISION.log`. It prints the actual path before
executing the cases. This opt-in suite runs separately from the merge gate.

## Cases

The numbered models are synthetic examples from the Snowflake audit. The
`probe_*` models use the synthetic inputs from the SQLite audit. Their table
fixtures are shared in `probe_rows.lua`. The expected rows for the seven deepest
case expressions come from evaluating their conditions on those inputs. The
decimal multiplication in `probe_h02_inv_num` expects `3 * 0.1 = 0.3`.

Case 09a from the audit has a model diagnostic, so it has no executable SQL.
The same diagnostic is asserted by
`image_projection_names_and_qualified_local_writes_have_exact_diagnostics`.
The vertical split diagnostic from 25a is covered by
`a_property_of_a_part_must_follow_from_its_filter_outside_the_part`.

The runner uses the `UTC` session timezone. Case 08 compares
timestamp strings with and without an explicit offset. Case 07a exercises
the same forms as catalog literals. Case 07b compiles a materialized Time
column and supplies a fixture of native `TIMESTAMP_NTZ` values in a CTE.
The fixture compares the instant, its UTC day and a timestamp predicate
without needing to create a Snowflake table.

Case 23 filters out the observation with no buyer before building the cube
levels, as specified in semantics §6. Its amount contributes to none of the
subtotals or the grand total. Case 24 checks the grand total over empty input.

Case 32 compares the native spelling of numeric text only on rows whose
`w` identifies the numeric branch. The string branch includes `"007"`
and compares its text exactly.

Case 51 checks that `Year:to_number()` extracts the calendar year.
`2026-01-01` yields `2026`, `1999-01-01` yields `1999`, and a missing
year stays `null`.

Case 52 checks compact JSON display of named, positional and nested tuples,
including null components, quote/backslash escaping, Unit, Bool, dates,
mixed scalar branches, references with full system IDs, an explicit label,
and facts with composite keys.
The same scalar printer is exercised by the SQLite conformance adapter.

Cases [90](models/90_lateral_alias_chain.lua) and
[91](models/91_lateral_alias_filter.lua) reuse expressions across projections
and filters. [Case 92](models/92_simplified_predicates.lua) checks nullable
predicates after simplification, including a `null` result for `settled`.
