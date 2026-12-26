
local f = tq.use("probe_inverse_shapes").build()
local t = f.target
local out = tq.namespace("inverse_shapes").Target:with_namespace(tq.file_namespace("o"))
out.v = t.identifier:inverse(t.identifier):with_namespace(tq.namespace("inverse_shapes")).value
return out
