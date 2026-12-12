
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)

s.Calendar = tq.dimension()
local calendar = s.Calendar:with_namespace(s)
calendar:declare("id", tq.product{day = tq.Day | nil, code = tq.Integer | nil}, {inverse = true})
calendar:declare("name", tq.String)
local dates = tq.catalog{schema = s.Calendar, rows = {
  {NAME = "zero"}, {DAY = "2026-01-01", NAME = "one"},
}}
dates.DAY = calendar.id.day
dates.CODE = calendar.id.code
dates.NAME = calendar.name
dwh.Calendar = dates
calendar:require_storage{from = {dwh.Calendar}}

local base = tq.use("probe_support").build(s, dwh)
local Event, event = base("Events", tq.Integer, {
  k = tq.Integer, a = tq.String | nil, b = tq.String | nil,
  ca = tq.Integer | nil, cb = tq.Integer | nil,
}, {
  {ID = 0, K = 0, A = "bad", B = "bad"},
  {ID = 1, K = 1, A = "2026-01-01", B = "2026-01-01"},
  {ID = 2, K = 2, A = "2026-01-01", B = "2026-01-01"},
  {ID = 3, K = 1, A = "2026-01-02", B = "bad"},
  {ID = 4, K = 2, A = "bad", B = "2026-01-02"},
  {ID = 5, K = 1, B = "bad"},
})
local a = calendar.id:inverse(tq.tuple{day = event.a:to_date(), code = event.ca}):with_namespace(s).name
local b = calendar.id:inverse(tq.tuple{day = event.b:to_date(), code = event.cb}):with_namespace(s).name
local out = Event:with_namespace(tq.file_namespace("output"))
out.id = event.id
out.first = Event:case{{event.k:eq(1), a}, {event.k:eq(2), b}}
out.second = Event:case{
  {event.k:eq(1), Event:case{{a:eq("one"), b:upper()}}},
  {event.k:eq(2), Event:case{{b:eq("one"), a:upper()}}},
}
return out
