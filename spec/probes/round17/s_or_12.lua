local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local v = r.b
for i = 1, 12 do v = v:or_(v) end
m.out.v = v
return m.out
