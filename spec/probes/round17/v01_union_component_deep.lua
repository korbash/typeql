local tq = require("typeql")
local f = require("inverse_shapes")(true, true)
local p = f.probe
local native = p:case{{p.tag:eq("scalar"), p.native}, {p.tag:eq("other"), p.native}, default = tq.tuple{batch = p.batch, detail = tq.tuple{line = p.line, code = p.code}}}
return f.show(f.lookup(f.target, p.tag, native))
