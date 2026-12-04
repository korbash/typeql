
local m = tq.use("probe_pbx").build({{ID = 1, X = 0}, {ID = 2, X = 5}, {ID = 3, X = 9}, {ID = 4, X = 13}, {ID = 5, X = 20}, {ID = 6}})
local p, out = m.p, m.out
-- w = x > 12 (conjunction of x > 0 .. x > 12); hand oracle: v = x + 2 if x > 12, x if x <= 12, NULL if x is NULL
local w = p.x:gt(0)
for i = 1, 12 do w = w:and_(p.x:gt(i)) end
local v = w:choose(p.x + 1, p.x)
out.v = w:choose(v + 1, v)
return out
