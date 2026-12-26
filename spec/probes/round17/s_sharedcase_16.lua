
local m = tq.use("probe_tv17").build()
local r = m.row
local w = r.b:and_(r.c)
local y = r.id.key[1]
for i = 1, 16 do y = m.rows:case{{w, y + 1}, {w:not_(), y - 1}, default = y} end
m.out.y = y
return m.out
