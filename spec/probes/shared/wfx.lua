local support = tq.use("probe_support")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = support.build(s, dwh)
local B, I, S = tq.Bool | nil, tq.Integer | nil, tq.String | nil
local T, F = true, false
local DEFAULT = {
  {ID = 1, D = "2026-03-01", OK = F, OK2 = T, G = 1, X = 10, K = 1},
  {ID = 2, D = "2026-02-01", OK = T, OK2 = F, G = 1, X = 20, K = 2},
  {ID = 3, D = "2026-05-01", OK = F, OK2 = T, G = 2, X = 30, K = 0},
  {ID = 4, D = "2026-04-01", OK = T, OK2 = T, G = 2, X = 40, K = 4},
  {ID = 5, D = "2026-04-15", OK = T, OK2 = F, G = 1, X = 50, K = 5},
  {ID = 6, OK = T, OK2 = T, G = 2, X = 60, K = 3}}
tq.namespace("probe_wfx").build = function(rows)
  local P, p = base("W", tq.Integer, {d = S, ok = B, ok2 = B, g = I, x = I, k = I}, rows or DEFAULT)
  local O = tq.file_namespace("output")
  local out = P:with_namespace(O)
  out.identifier = p.id.key[1]
  -- `out.identifier` is visible on every subset of P.
  local function view(set) s.Sel = set; return s.Sel:with_namespace(O) end
  return {s = s, P = P, p = p, out = out, O = O, view = view, dd = p.d:to_date(),
    day = function(t) return tq.value(tq.Day, t) end}
end
