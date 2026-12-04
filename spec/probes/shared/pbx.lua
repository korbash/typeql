local support = tq.use("probe_support")
-- probe-B fixture: P rows (three-valued Bools, ints, date texts, keys into U), U (users with boss), Cal (days).
local s = tq.namespace("pbx")
local dwh = tq.file_namespace("physical")
tq.use(s)
tq.set_default_namespace(s)
local base = support.build(s, dwh)
local I, B, S = tq.Integer | nil, tq.Bool | nil, tq.String | nil
local DEFAULT_U = {
  {ID = 1, UX = 10, UD = "2026-01-01", NAME = "u1", BK = 2},
  {ID = 2, UX = 20, UD = "2026-01-02", NAME = "u2", BK = 3},
  {ID = 3, UD = "2026-01-03", NAME = "u3", BK = 1},
  {ID = 4, UX = 40, NAME = "u4"}}
tq.namespace("probe_pbx").build = function(rows, urows)
  local P, p = base("P", tq.Integer, {b = B, c = B, e = B, x = I, y = I, z = I, d = S, d2 = S, g = I, k = I, k2 = I}, rows)
  local U, u = base("U", tq.Integer, {ux = I, ud = S, name = tq.String, bk = I}, urows or DEFAULT_U)
  local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
    {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1"},
    {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"},
    {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3"}})
  p.buyer = u.id:inverse(p.k)
  p.seller = u.id:inverse(p.k2)
  u.boss = u.id:inverse(u.bk)
  local function cn(day) return cal.id:inverse(day):with_namespace(s).name end
  local function uo(key) return u.id:inverse(key):with_namespace(s) end
  local O = tq.file_namespace("output")
  local out = P:with_namespace(O)
  out.id = p.id
  local function view(set, name) name = name or "Sel"; s[name] = set; local o = s[name]:with_namespace(O); o.id = p.id; return o end
  return {s = s, P = P, p = p, U = U, u = u, Cal = Cal, cal = cal, cn = cn, uo = uo, out = out, O = O, view = view,
    day = function(t) return tq.value(tq.Day, t) end}
end
