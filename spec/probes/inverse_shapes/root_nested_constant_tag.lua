
local f = tq.use("probe_inverse_shapes").build()
return f.show(f.lookup(f.target, "nested", tq.tuple{batch = f.probe.batch, line = f.probe.line}))
