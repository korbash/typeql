
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
for i = 1, 32 do v = r.c:choose(v, v:not_()) end
m.out.v = v
return m.out
