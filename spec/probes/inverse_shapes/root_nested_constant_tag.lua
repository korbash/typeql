local tq = require("typeql")
local f = require("inverse_shapes")()
return f.show(f.lookup(f.target, "nested", tq.tuple{batch = f.probe.batch, line = f.probe.line}))
