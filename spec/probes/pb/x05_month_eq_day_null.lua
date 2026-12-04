
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = F, E = T, D = "2026-01-02"},
  {ID = 2, B = F, E = T},
  {ID = 3, B = T, E = F, D = "2026-02-01"}})
local p, P, out, day = m.p, m.P, m.out, m.day
local mo = p.d:to_date():to_month()
-- hand oracle: eq of a NULL month is NULL; choose(NULL) is NULL
-- id1: mo=2026-01-01 -> eq false -> v = b = false ; id2: mo NULL -> eq NULL, v NULL ; id3: mo=2026-02-01 -> false -> v = b = true
out.eq = mo:eq(day("2026-01-02"))
out.v = mo:eq(day("2026-01-02")):choose(p.e, p.b)
out.w = P:case{{mo:eq(day("2026-01-02")):not_(), "not-eq"}, default = "else"}
return out
