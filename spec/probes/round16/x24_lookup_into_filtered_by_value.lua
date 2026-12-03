local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.n.Big = f.Target:filter(f.target.value:gt(150))
local big = f.n.Big:with_namespace(f.n)
return f.show{v = f.fact(p.tag, p.n, big).value}
