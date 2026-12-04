local f = tq.use("probe_inverse_shapes").build()
local key = f.lookup(f.target, f.probe.tag, f.probe.native)
local out = key:image{"value"}
out.total = f.probe.seq:sum{by = key}
return out
