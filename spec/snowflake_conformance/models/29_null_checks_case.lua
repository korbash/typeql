local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {f = tq.Bool | nil, c = tq.String | nil, n = tq.Integer | nil}, {
  {ID = 1, F = true, C = "RU", N = 0},
  {ID = 2, F = false, C = "KZ", N = 5},
  {ID = 3, C = "US"},
  {ID = 4, F = true},
})
local out = A:with_namespace(O)
out.id = a.id
out.br = A:case{{a.f, "t"}, {a.f:is(false), "f"}, default = "null"}
out.inlist = a.c:is("RU", "KZ", nil)
out.notin = a.c:is_not("RU", nil)
out.fnull = a.f:is()
out.ne = a.c:ne("RU")
out.safe = A:case{{a.n:ne(0), 10 / a.n}, default = -1}
out.div = 10 / a.n
out.cmp = a.n:gt(1):choose("big", "small")
out.co = a.n:coalesce(-7)
return out
