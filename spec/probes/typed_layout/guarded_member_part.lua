local f = tq.use("probe_u16").build({
  {tag="i", kind="int", table="T_INT"},
  {tag="j", kind="int", table="T_INT2"},
})
local p = f.probe
local found = f.fact(p.seq:literal("i", tq.String), p.n)
local value = f.Probe:case{{p.seq:lt(8), found}}
local target = f.Target:filter(f.target.value:gt(101))
return f.show{member=value:is(target)}
