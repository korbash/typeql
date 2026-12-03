local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
f.n.Sub = f.Target:filter(f.target.id.source:eq("j"))
local sub = f.n.Sub:with_namespace(f.n)
return f.show{v = f.fact(p.tag, p.n, sub).value}
