local f = require("inverse_shapes")()
local value = f.lookup(f.target, f.probe.tag, f.probe.native)
local out = f.probe:filter(value:gt(15))
out.seq = f.probe.seq
out.value = value
return out
