local Q, q, out, triple, pair = tq.use("tuple_role_probes").build()
local key = Q:case{{q.ok, triple}, default = pair}
out.label = Q:case{
  {key:eq(tq.tuple(1, 2, 3)), "triple"},
  {key:eq(tq.tuple(tq.tuple(1, 2), 3)), "pair"},
  default = "other",
}
return out
