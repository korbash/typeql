
local f = tq.use("probe_u16").build({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local v = p.n
for _ = 1, 16 do
  local x = f.fact(p.tag, v)
  v = f.Probe:case{{x:is_not(), x.value - 100}, default = v}
end
return f.show{v = v}
