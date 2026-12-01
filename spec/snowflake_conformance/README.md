# Snowflake conformance

Most models use finite `tq.catalog` inputs. The command below runs `typeql check`,
compiles the model through Explorer, executes the saved generation on Snowflake,
and compares its columns and rows with `cases.json`. Row order can vary.
Repeated rows, exact numeric values and nanosecond-precision instants are compared.
Case entries can supply execution `parameters` and reuse a model by name.

```sh
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- snowflake REVISION
```

Build the SDK first. Set `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_USER`,
`SNOWFLAKE_DATABASE`, and `SNOWFLAKE_PRIVATE_KEY` in the caller's environment.
For a development build, save the SDK sources, build from that snapshot and
supply its full commit ID as `REVISION`. An installed SDK supplies its embedded
revision, so omit `REVISION` when running against that SDK. Append case
names to run specific models. Results and failures are recorded in the
[revision-specific journals](../../target/snowflake-conformance/),
`target/snowflake-conformance/REVISION.log`.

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

Case 51 checks `Year:to_number()`: `2026-01-01` yields `2026`,
`1999-01-01` yields `1999`, and a missing year stays `null`.
The operation extracts the calendar year rather than parsing the date as a number.

Case 52 checks compact JSON display of named, positional and nested tuples,
including null components, quote/backslash escaping, Unit, Bool, dates,
mixed scalar branches, reference roles with and without `_value`, and facts
whose identity is a tuple.
The same scalar printer is exercised by the SQLite conformance adapter.
