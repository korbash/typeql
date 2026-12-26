
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.U = tq.dimension{key = tq.Integer}
local U = s.U:with_namespace(s)

U:declare("name", tq.String)
U:declare("city", tq.String | nil)
local t1 = tq.catalog{schema = s.U, rows = {{ID = 1, NAME = "a"}, {ID = 2, NAME = "b"}, {ID = 9007199254740993, NAME = "c"}}}
t1.ID = U.id.key[1]; t1.NAME = U.name
dwh.T1 = t1
local t2 = tq.catalog{schema = s.U, rows = {{ID = 9007199254740993, CITY = "x"}, {ID = 2}, {ID = 1, CITY = "y"}}}
t2.ID = U.id.key[1]; t2.CITY = U.city
dwh.T2 = t2
U:require_storage{from = {dwh.T1, dwh.T2}}
local Deal, deal = base("Deal", tq.Integer, {uid = tq.Integer | nil}, {
  {ID = 10, UID = 1}, {ID = 11, UID = 1}, {ID = 12, UID = 9007199254740993},
  {ID = 13, UID = 9007199254740992}, {ID = 14}})
local buyer = U.id.key[1]:inverse(deal.uid)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.bname = buyer.name
out.bcity = buyer.city
out.has = buyer:is_not()
return out
