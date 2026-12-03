local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}})
local p = f.probe
local v = p.seq
for i = 1, 16 do
  local w = f.Probe:case{{p.n:gt(i % 3), v + 1}, default = v}
  v = f.Probe:case{{p.c:eq(1), w}, {p.c:eq(2), w * 2 - v}, default = w}
end
return f.show{v = v}
