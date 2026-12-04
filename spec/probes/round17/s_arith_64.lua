
local m = tq.use("probe_tv17").build()
local r = m.row
local y = r.x
for i = 1, 64 do y = y - y + y * 0 + 1 end
m.out.y = y
return m.out
