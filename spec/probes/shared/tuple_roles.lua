local support = tq.use("probe_support")

local probes = tq.namespace("tuple_role_probes")

function probes.build()
  local data = tq.namespace("tuple_role_data")
  local base = support.build(data, tq.file_namespace("storage"))
  local Q, q = base("Q", tq.Integer, {a = tq.Integer, b = tq.Integer, c = tq.Integer | nil, ok = tq.Bool}, {
    {ID = 1, A = 1, B = 2, C = 3, OK = true},
    {ID = 2, A = 1, B = 2, C = 3, OK = false},
    {ID = 3, A = 1, B = 2, OK = true},
    {ID = 4, A = 2, B = 2, C = 3, OK = true},
    {ID = 5, A = 1, B = 3, C = 3, OK = false},
  })
  local out = Q:with_namespace(tq.file_namespace("out"))
  out.identifier = q.id.key[1]
  local ab = tq.tuple(q.a, q.b)
  return Q, q, out, tq.tuple(q.a, q.b, q.c), tq.tuple(ab, q.c)
end
