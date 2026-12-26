local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.U = tq.dimension{key = tq.Integer}
local u = s.U:with_namespace(s)

u:declare("name", tq.String | nil)
u:declare("country_id", tq.Integer | nil)
u:declare("score", tq.Integer | nil)
u:declare("utxt", tq.String(tq.Number) | nil)
local mu = s.U:materialized_as{database = "fixture", table = "Q3U", key = {"ID"}}
mu.ID = u.id.key[1]
mu.NAME = u.name
mu.COUNTRY = u.country_id
mu.SCORE = u.score
mu.TXT = u.utxt
dwh.Q3U = mu
u:require_storage{from = {dwh.Q3U}}
s.C = tq.dimension{key = tq.Integer}
local c = s.C:with_namespace(s)
c.cid = c.id.key[1]
c:declare("cname", tq.String)
c:declare("cflag", tq.Bool | nil)
local mc = s.C:materialized_as{database = "fixture", table = "Q3C", key = {"ID"}}
mc.ID = c.id.key[1]
mc.NAME = c.cname
mc["__typeql_present"] = c.cflag
dwh.Q3C = mc
c:require_storage{from = {dwh.Q3C}}
s.D = tq.dimension{key = tq.Integer}
local d = s.D:with_namespace(s)
d.did = d.id.key[1]
d:declare("buyer_id", tq.Integer | nil)
d:declare("seller_id", tq.Integer | nil)
d:declare("amt", tq.Integer | nil)
d:declare("kind", tq.String)
d:declare("txt", tq.String(tq.Number) | nil)
d:declare("ev_id", tq.Integer | nil)
d:declare("dzone", tq.String)
local md = s.D:materialized_as{database = "fixture", table = "Q3D", key = {"ID"}}
md.ID = d.id.key[1]
md.BUYER = d.buyer_id
md.SELLER = d.seller_id
md.AMT = d.amt
md.KIND = d.kind
md.TXT = d.txt
md.EV = d.ev_id
md.DZONE = d.dzone
dwh.Q3D = md
d:require_storage{from = {dwh.Q3D}}
local buyer = u.id.key[1]:inverse(d.buyer_id):with_namespace(s)
local seller = u.id.key[1]:inverse(d.seller_id):with_namespace(s)
local ucountry = c.id.key[1]:inverse(u.country_id):with_namespace(s)
local bc = c.id.key[1]:inverse(buyer.country_id):with_namespace(s)
local sc = c.id.key[1]:inverse(seller.country_id):with_namespace(s)
s.E = tq.dimension{key = tq.Integer}
local e = s.E:with_namespace(s)
e.eid = e.id.key[1]
e:declare("ts", tq.Time | nil)
local me = s.E:materialized_as{database = "fixture", table = "Q3E", key = {"ID"}}
me.ID = e.id.key[1]
me.TS = e.ts
me.TS2 = tq.unused
me.ZONE = tq.unused
dwh.Q3E = me
e:require_storage{from = {dwh.Q3E}}
local ev = e.id.key[1]:inverse(d.ev_id):with_namespace(s)
local out = s.D:with_namespace(O)
out.identifier = d.did
local K = tq.tuple{b = d.buyer_id, k = d.kind}
local a = d.amt:sum{by = K}:at(K)
out.v = s.D:case{{a:is_not(), buyer.name}, default = "none"}
return out
