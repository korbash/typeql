
local m = tq.use("probe_tv17").build()
local r = m.row
local v = r.b
local rows = m.rows
for i = 1, 16 do
  v = v:and_(r.c:or_(v))
  rows = rows:filter(v)
end
return rows
