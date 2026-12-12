
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.Det = tq.dimension()
local Det = s.Det:with_namespace(s)
Det:declare("id", tq.product{n = tq.Number, s = tq.String}, {inverse = true})
Det:declare("label", tq.String)
local t = tq.catalog{schema = s.Det, rows = {{N = 7, S = "a", LABEL = "seven"}, {N = 0.5, S = "b", LABEL = "half"}, {N = 9007199254740993, S = "c", LABEL = "big"}}}
t.N = Det.id.n; t.S = Det.id.s; t.LABEL = Det.label
dwh.DET = t
Det:require_storage{from = {dwh.DET}}
local A, a = base("A", tq.Integer, {p = tq.String, q = tq.String, k = tq.Integer}, {
  {ID = 1, P = "7", Q = "a", K = 7},
  {ID = 2, P = "0.50", Q = "b", K = 0},
  {ID = 3, P = "9007199254740993", Q = "c", K = 9007199254740993},
})
local out = A:with_namespace(O)
out.id = a.id
out.by_double = Det.id:inverse(tq.tuple{n = a.p:to_number(), s = a.q}).label
out.by_int = Det.id:inverse(tq.tuple{n = a.k, s = a.q}).label
return out
