local fields = tq.namespace("promise_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)

tq.namespace("promise_probes").build = function(kind)
  local Fact, f = base("Fact", tq.Integer, {
    x=tq.Integer, divisor=tq.NonZeroNumber, date_text=tq.String(tq.Date), number_text=tq.String(tq.Number),
    raw_divisor=tq.Number | nil, raw_date=tq.String | nil, raw_number=tq.String | nil,
  }, {
    {ID=1, X=12, DIVISOR=3, DATE_TEXT="2026-01-02", NUMBER_TEXT="12.5",
      RAW_DIVISOR=4, RAW_DATE="2026-02-03", RAW_NUMBER="3.5"},
    {ID=2, X=10, DIVISOR=-2, DATE_TEXT="2026-02-04", NUMBER_TEXT="-2",
      RAW_DIVISOR=0, RAW_DATE="bad date", RAW_NUMBER="not a number"},
    {ID=3, X=20, DIVISOR=2, DATE_TEXT="2026-03-01", NUMBER_TEXT="7"},
  })
  local out = Fact:with_namespace(tq.file_namespace("output"))
  out.identifier = f.id.key[1]
  if kind == "operations" then
    out.date = f.date_text:to_date()
    out.number = f.number_text:to_number()
    out.ratio = f.x / f.divisor
    out.literal = f.x / 2
  elseif kind == "membership" then
    out.date = f.raw_date:is(tq.String(tq.Date))
    out.number = f.raw_number:is(tq.String(tq.Number))
    out.divisor = f.raw_divisor:is(tq.NonZeroNumber)
  else
    out.date = Fact:case{{f.id.key[1]:eq(1), f.raw_date:to_date()}}
    out.number = f.raw_number:to_number()
    out.ratio = f.x / f.raw_divisor
  end
  return out
end
