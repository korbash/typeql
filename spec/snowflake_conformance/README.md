# Snowflake conformance

Each model uses finite `tq.catalog` inputs. The command below compiles each
model through Explorer, executes the saved generation on Snowflake, and compares
its columns and rows with `cases.json`. Row order can vary. Repeated rows and
exact numeric values are compared.

```sh
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- snowflake
```

Build the SDK first. Set `SNOWFLAKE_ACCOUNT`, `SNOWFLAKE_USER`,
`SNOWFLAKE_DATABASE`, and `SNOWFLAKE_PRIVATE_KEY` in the caller's environment.
Pass case names to run specific models. Running this suite is independent of the
merge gate.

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
