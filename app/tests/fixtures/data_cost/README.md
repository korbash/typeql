# Paid deals and buyer countries

This directory is a standalone TypeQL project within the SDK checkout. Run these
commands here with a matching SDK build. They compile SQL without loading either
JSON file or contacting a warehouse.

```sh
typeql sql paid.lua --explain
typeql sql paid.lua --explain-cost --json
typeql sql paid.lua --max-lag 15m
typeql sql id.lua --max-lag 5m
```

The first command explains the default M1–M3 plan. The second opts into
[row-cost search](../../../../docs/materialization-planning.md#экспериментальный-поиск-по-строкам)
without supplying observations. To run checks and pass a validated snapshot
to `typeql sql`, follow the [CLI walkthrough](../../../../docs/data-validation.md#пример-с-оплаченными-сделками).

[model.lua](model.lua) publishes three tables in `dwh`. Each report uses its
own file namespace for its output fields on `shop.Paid`. These are ordinary
storage bindings. The inputs describe two independent verification runs,
with no revision or publication order between the files.

| Source | Maximum lag | What the report can read |
| --- | --- | --- |
| `DEALS` | 5 minutes | Deal ID, status, receipt flag and buyer ID |
| `USERS` | 10 minutes | Country by user ID |
| `EVENTS_WIDE` | 2 hours | Deal ID, status and buyer country on rows with `KIND = 'deal'` |

The compiler infers each row key from the corresponding total injective ID.
The 15-minute storage check in the model proves recovery for a view of
`Deal` via `DEALS` and the referenced users. It leaves both paths available
to unrestricted queries.

[paid.lua](paid.lua) can read the stored country or look it up with a left
join after filtering paid deals. At 15 minutes only the lookup qualifies.
At 5 minutes the country is unavailable, so `typeql sql paid.lua --max-lag 5m`
should fail. [id.lua](id.lua) still qualifies using just `DEALS`.

## SQLite inputs

Load one file at a time using the [SQL probe table format](../../../../spec/probes/tables).
Each array entry supplies a database name, a table name, typed fields and rows.
For direct SQLite checks attach an in-memory database as `dwh`. Preserve NULLs
and duplicate IDs when loading rows.

[clean.json](clean.json) has 6 deals, 3 users and 9 events. Only 6 events
represent deals. Two other events also have status `paid`, so omitting the
kind filter would add rows. Both paths should yield the following result
for `paid.lua`, shown in ID order. The second report returns just the IDs.

| id | country |
| ---: | --- |
| 1 | DE |
| 2 | NULL |
| 3 | NULL |
| 4 | DE |

Deal 2 has no buyer. Deal 3 has buyer 20 whose country is NULL. Buyer 30 has
the empty string as country. Deals 2 and 3 both have logical amount zero,
from a missing amount and a stored zero respectively.

For a receipt check, compare `HAS_RECEIPT` with `STATUS = 'paid'` on rows
with a key. The same pass counts 4 paid deals. Admit this count only after
the required key and field checks pass. This check does not evaluate the
`failed` predicate, so it supplies no count for `shop.Failed`.

[dirty.json](dirty.json) keeps the same schema and introduces these faults.

| Input | Expected evidence |
| --- | --- |
| `DEALS` | 8 physical rows, one NULL ID, one repeated key (6), false receipt flag for paid deal 1, missing buyer 99 for deal 4 |
| `EVENTS_WIDE` | Deal 5 missing, extra deal 7, wrong country for deal 1 and wrong status for deal 2 |

The dirty input has 5 paid rows, including one with a NULL ID. That leaves
4 keyed rows with paid status, just as on the clean input. The failed key
checks prevent using that number as a logical fact count. Compare countries
only where the buyer lookup is valid. Even the clean and dirty event lists have equal
sizes after filtering by kind, so check individual keys as well.

## Cost comparison

Use hypothetical observations for the large workload separately from the
small SQLite inputs. With 1,000,000 deals, 100,000 users and 1,500,000 events,
a scan and filter of events costs 3,000,000 row operations. The lookup path
costs 2,200,000 plus the estimated paid population. An observed 20,000 paid
deals favors the lookup at 2,220,000. Without that observation the full
1,000,000-deal bound gives 3,200,000 and favors the wide scan. The
[planner regression](../../../src/model_builder/callable_rebuild_tests/cost_selection.rs)
uses synthetic observations to exercise this change in plan. The counts
from these small SQLite inputs cannot reproduce the million-row workload.
