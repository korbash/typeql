local f = require("inverse_shapes")(true)
return f.show(f.lookup(f.target, f.probe.tag, f.probe.native))
