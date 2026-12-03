local tq = require("typeql")
local f = require("inverse_shapes")(false, true)
local native = tq.tuple{batch = f.probe.batch, detail = tq.tuple{line = f.probe.line, code = f.probe.code}}
return f.show(f.lookup(f.target, "nested", native))
