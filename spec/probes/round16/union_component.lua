
local f = tq.use("probe_inverse_shapes").build()
local p = f.probe
local native = p:case{{p.tag:eq("scalar"), p.native}, default = tq.tuple{batch = p.batch, line = p.line}}
return f.show(f.lookup(f.target, p.tag, native))
