
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.U = tq.dimension{key = tq.Integer}
local U = s.U:with_namespace(s)

U:declare("name", tq.String)
U:declare("vip", tq.Bool)
U:declare("score", tq.Integer | nil)
local t1 = tq.catalog{schema = s.U, rows = {
  {ID = 1, NAME = "a", VIP = true}, {ID = 2, NAME = "b", VIP = false},
  {ID = 9007199254740993, NAME = "c", VIP = true}, {ID = 9007199254740992, NAME = "d", VIP = false}}}
t1.ID = U.id.key[1]; t1.NAME = U.name; t1.VIP = U.vip
dwh.T1 = t1
local vips = s.U:filter(U.score:is_not(nil))
local t2 = tq.catalog{schema = vips, rows = {{ID = 1, SCORE = 5}, {ID = 9007199254740993, SCORE = 7}}}
t2.ID = vips:with_namespace(s).id.key[1]; t2.SCORE = vips:with_namespace(s).score
dwh.T2 = t2
U:require_storage{from = {dwh.T1, dwh.T2}}
local out = s.U:with_namespace(O)
out.identifier = U.id.key[1]
out.name = U.name
out.score = U.score
return out
