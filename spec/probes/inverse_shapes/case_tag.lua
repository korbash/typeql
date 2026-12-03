local f = require("inverse_shapes")()
local tag = f.probe:case{{f.probe.tag:eq("scalar"), "scalar"}, default = "nested"}
return f.show(f.lookup(f.target, tag, f.probe.native))
