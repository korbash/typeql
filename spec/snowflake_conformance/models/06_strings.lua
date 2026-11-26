local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {s = tq.String | nil}, {
  {ID = 1, S = "it's \"q\""},
  {ID = 2, S = "line1\nline2"},
  {ID = 3, S = "юникод ✓ 😀"},
  {ID = 4, S = ""},
  {ID = 5},
  {ID = 6, S = "back\\slash"},
  {ID = 7, S = "tab\there $$ x"},
})
local out = A:with_namespace(O)
out.id = a.id
out.s = a.s
out.has_q = a.s:contains("q")
out.empty = a.s:eq("")
out.isnull = a.s:is()
out.up = a.s:upper()
out.co = a.s:coalesce("<null>")
return out
