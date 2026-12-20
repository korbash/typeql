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
local mc = s.C:materialized_as{database = "fixture", table = "Q3C", key = {"ID"}}
mc.ID = c.id.key[1]
mc.NAME = c.cname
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
local md = s.D:materialized_as{database = "fixture", table = "Q3D", key = {"ID"}}
md.ID = d.id.key[1]
md.BUYER = d.buyer_id
md.SELLER = d.seller_id
md.AMT = d.amt
md.KIND = d.kind
md.TXT = d.txt
dwh.Q3D = md
d:require_storage{from = {dwh.Q3D}}
local buyer = u.id.key[1]:inverse(d.buyer_id):with_namespace(s)
local seller = u.id.key[1]:inverse(d.seller_id):with_namespace(s)
local ucountry = c.id.key[1]:inverse(u.country_id):with_namespace(s)
local bc = c.id.key[1]:inverse(buyer.country_id):with_namespace(s)
local sc = c.id.key[1]:inverse(seller.country_id):with_namespace(s)
s.L = tq.dimension{key = tq.Integer}
local l = s.L:with_namespace(s)
l.lid = l.id.key[1]
l:declare("k1", tq.Integer | nil)
l:declare("k2", tq.Integer | nil)
l:declare("lname", tq.String | nil)
local ml = s.L:materialized_as{database = "fixture", table = "Q3L", key = {"ID"}}
ml.ID = l.id.key[1]
ml["BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB_K1"] = l.k1
ml["BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB_K2"] = l.k2
ml.NAME = l.lname
dwh.Q3L = ml
l:require_storage{from = {dwh.Q3L}}
local r1 = u.id.key[1]:inverse(l.k1):with_namespace(s)
local r2 = u.id.key[1]:inverse(l.k2):with_namespace(s)
local out = s.L:with_namespace(O)
out.identifier = l.lid
out.c1 = l.lid:count{by = l.k1}:at(l.k1)
out.s2 = r2.score
out.s1 = r1.score
return out
