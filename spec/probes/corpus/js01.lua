
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local base = tq.use("probe_support").build(s, dwh)
local Q, q = base("Q", tq.Integer, {v = tq.String | nil, x = tq.Number | nil, f = tq.Bool | nil}, {
  {ID = 1, V = 'q"uote', X = 9007199254740993, F = true},
  {ID = 2, V = "back\\slash", X = 1e20, F = false},
  {ID = 3, V = "nl\nline\ttab\rcr", X = 1e-7},
  {ID = 4, V = "ctl\1\31", X = 0.1},
  {ID = 5, V = "uni é 😀 \u{2028} \u{2029}", X = 0.30000000000000004},
  {ID = 6, V = "nul\0mid", X = -0.25},
  {ID = 7, V = "", X = 123456789.125},
  {ID = 8, X = -5},
  {ID = 9, V = "del\127/<tag>&\u{FEFF}", X = 1e300},
  {ID = 10, V = "\\\"", X = 0},
  {ID = 11, V = "end\\", X = 12345678901234567890},
  {ID = 12, V = "x", X = -1e-300}})

local out = Q:with_namespace(O)
out.identifier = q.id.key[1]
out.j = tq.tuple(q.v, q.id.key[1])
out.o = tq.tuple{v = q.v, identifier = q.id.key[1]}
out.raw = q.v
return out
