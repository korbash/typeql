
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
for i = 1, 12 do v = v:or_(v) end
m.out.v = v
return m.out
