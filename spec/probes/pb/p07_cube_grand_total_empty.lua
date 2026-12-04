
local T, F = true, false
local m = tq.use("probe_pbx").build({
})
local p, P, out, day = m.p, m.P, m.out, m.day
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
local report = tq.use("probe_cube").build
local function roles(input) return {g10 = input.g * 10, bb = input.b} end
return report(P, m.s, roles, {"g10", "bb"}, {{}, {"g10"}, {"g10", "bb"}},
  {cnt = function(input, key) return input:count{by = key} end,
   sx = function(input, key) return (input.x + 1):sum{by = key} end})
