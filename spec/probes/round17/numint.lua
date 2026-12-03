local tq = require("typeql")
local f = require("inverse_shapes")()
local p = f.probe
local native = p:case{{p.tag:eq("scalar"):and_(p.seq:eq(3)), p.native:to_number() / 2}, {p.tag:eq("scalar"), p.native}, default = tq.tuple{batch = p.batch, line = p.line}}
return f.show(f.lookup(f.target, p.tag, native))
