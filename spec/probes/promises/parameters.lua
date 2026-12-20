local fields = tq.namespace("parse_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)

local instant = tq.String(tq.DateTime)
local Fact, f = base("Fact", tq.Integer, {
  raw = tq.String | nil, declared = instant | nil, integer = tq.String(tq.Integer),
}, {
  {ID=1, RAW="2026-02-03T02:00:00+02:00", DECLARED="2026-02-03T02:00:00+02:00", INTEGER="23"},
  {ID=2, RAW="3.5", INTEGER="-20.0"},
  {ID=3, RAW="13:14:15", INTEGER="2e3"},
  {ID=4, RAW="false", INTEGER="1"},
  {ID=5, RAW="4.0", INTEGER="0"},
  {ID=6, RAW="not a value", INTEGER="2"},
  {ID=7, INTEGER="3"},
})
local out = Fact:with_namespace(tq.file_namespace("output"))
out.identifier = f.id.key[1]
out.int = f.raw:is(tq.String(tq.Integer))
out.number = f.integer:to_number()
out.bool = f.raw:is(tq.String(tq.Bool))
out.clock = f.raw:is(tq.String(tq.TimeOfDay))
out.instant = f.raw:is(tq.String(tq.Time))
out.expected = f.declared:to_datetime()
out.parsed = Fact:case{{f.raw:is(instant), f.raw:to_datetime()}}
out.optional = f.raw:is(instant | nil)
return out
