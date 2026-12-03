local f = require("inverse_shapes")()
return f.show(f.lookup(f.target, "scalar", f.probe.native * 1.0))
