
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Calendar = tq.dimension{key = tq.String}
local calendar = s.Calendar:with_namespace(s)
calendar:declare("identifier", tq.product{day = tq.Day | nil, code = tq.Integer | nil}, {inverse = true})
calendar.name = calendar.id.key[1]
local dates = tq.catalog{schema = s.Calendar, rows = {
  {NAME = "zero"}, {DAY = "2026-01-01", NAME = "one"}, {DAY = "2026-01-01", CODE = 7, NAME = "seven"}, {CODE = 7, NAME = "nullseven"},
}}
dates.DAY = calendar.identifier.day
dates.CODE = calendar.identifier.code
dates.NAME = calendar.id.key[1]
dwh.Calendar = dates
calendar:require_storage{from = {dwh.Calendar}}
local base = tq.use("probe_support").build(s, dwh)
local Event, event = base("Events", tq.Integer, {k = tq.Integer, a = tq.String | nil, b = tq.String | nil, ca = tq.Integer | nil, cb = tq.Integer | nil}, {
  {ID = 1, K = 1, A = "2026-01-01", B = "2026-01-01", CB = 7},
  {ID = 2, K = 2, CB = 7},
  {ID = 3, K = 3, A = "bad", CA = 1, B = "2026-01-02"},
  {ID = 4, K = 4, A = "2026-01-01", CA = 7},
  {ID = 5, K = 5, CA = 9, B = "bad", CB = 7},
})
local a = calendar.identifier:inverse(tq.tuple{day = event.a:to_date(), code = event.ca}):with_namespace(s).name
local b = calendar.identifier:inverse(tq.tuple{day = event.b:to_date(), code = event.cb}):with_namespace(s).name
local out = Event:with_namespace(tq.file_namespace("output"))
out.identifier = event.id.key[1]
out.x = Event:case{{event.k:ne(5), Event:case{{b:is_not(), Event:case{{event.k:ne(3), a}}}}}}
out.y = Event:case{{event.k:ne(3), Event:case{{a:is_not(), Event:case{{event.k:ne(5), b}}}}}}
return out
