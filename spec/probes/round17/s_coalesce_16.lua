local tq = require("typeql")
local m = require("tv17")()
local r = m.row
local y = r.x
for i = 1, 16 do y = (y + 1):coalesce(y, 0) end
m.out.y = y
return m.out
