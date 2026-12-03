local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.v = G:case{{g.k:eq(99), g.a}}:coalesce(G:case{{g.ok:and_(g.big:gt(-10)), (g.big * 2) + 0}}):coalesce(G:case{{g.ok:and_(g.big:gt(299990)), (g.big * 2) + 1}}):coalesce(G:case{{g.ok:and_(g.big:gt(599990)), (g.big * 2) + 2}}):coalesce(G:case{{g.ok:and_(g.big:gt(899990)), (g.big * 2) + 3}}):coalesce(G:case{{g.ok:and_(g.big:gt(1199990)), (g.big * 2) + 4}}):coalesce(G:case{{g.ok:and_(g.big:gt(1499990)), (g.big * 2) + 5}}):coalesce(G:case{{g.ok:and_(g.big:gt(1799990)), (g.big * 2) + 6}}):coalesce(G:case{{g.ok:and_(g.big:gt(2099990)), (g.big * 2) + 7}}):coalesce(G:case{{g.ok:and_(g.big:gt(2399990)), (g.big * 2) + 8}}):coalesce(G:case{{g.ok:and_(g.big:gt(2699990)), (g.big * 2) + 9}}):coalesce(G:case{{g.ok:and_(g.big:gt(2999990)), (g.big * 2) + 10}}):coalesce(G:case{{g.ok:and_(g.big:gt(3299990)), (g.big * 2) + 11}}):coalesce(G:case{{g.ok:and_(g.big:gt(3599990)), (g.big * 2) + 12}}):coalesce(G:case{{g.ok:and_(g.big:gt(3899990)), (g.big * 2) + 13}}):coalesce(G:case{{g.ok:and_(g.big:gt(4199990)), (g.big * 2) + 14}}):coalesce(G:case{{g.ok:and_(g.big:gt(4499990)), (g.big * 2) + 15}}):coalesce(G:case{{g.ok:and_(g.big:gt(4799990)), (g.big * 2) + 16}}):coalesce(G:case{{g.ok:and_(g.big:gt(5099990)), (g.big * 2) + 17}}):coalesce(G:case{{g.ok:and_(g.big:gt(5399990)), (g.big * 2) + 18}}):coalesce(G:case{{g.ok:and_(g.big:gt(5699990)), (g.big * 2) + 19}}):coalesce(0)
return out
