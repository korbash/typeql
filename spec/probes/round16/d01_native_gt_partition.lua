local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT", filter = function(t) return t.id.source:eq("i"):and_(t.id.native:lt(3)) end},
  {tag = "i", kind = "int", table = "T_INT2", filter = function(t) return t.id.source:eq("i"):and_(t.id.native:gt(2)) end}})
local p = f.probe
return f.show{v = f.fact("i", p.n).value}
