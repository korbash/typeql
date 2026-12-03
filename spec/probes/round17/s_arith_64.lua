local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local y = r.x
for i = 1, 64 do y = y - y + y * 0 + 1 end
m.out.y = y
return m.out
