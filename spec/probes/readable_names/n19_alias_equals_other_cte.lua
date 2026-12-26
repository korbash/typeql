local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.U = tq.dimension{key = tq.Integer}
local u = s.U:with_namespace(s)

u:declare("name", tq.String | nil)
u:declare("country_id", tq.Integer | nil)
u:declare("referrer_id", tq.Integer | nil)
u:declare("score", tq.Integer | nil)
local mu = s.U:materialized_as{database = "fixture", table = "USERS", key = {"ID"}}
mu.ID = u.id.key[1]
mu.NAME = u.name
mu.COUNTRY = u.country_id
mu.REFERRER = u.referrer_id
mu.SCORE = u.score
dwh.USERS = mu
u:require_storage{from = {dwh.USERS}}
s.C = tq.dimension{key = tq.Integer}
local c = s.C:with_namespace(s)
c.cid = c.id.key[1]
c:declare("cname", tq.String)
c:declare("crows", tq.Integer | nil)
local mc = s.C:materialized_as{database = "fixture", table = "COUNTRIES", key = {"ID"}}
mc.ID = c.id.key[1]
mc.NAME = c.cname
mc.ROWS = c.crows
dwh.COUNTRIES = mc
c:require_storage{from = {dwh.COUNTRIES}}
s.D = tq.dimension{key = tq.Integer}
local d = s.D:with_namespace(s)
d.did = d.id.key[1]
d:declare("buyer_id", tq.Integer | nil)
d:declare("seller_id", tq.Integer | nil)
d:declare("broker_id", tq.Integer | nil)
d:declare("amt", tq.Integer | nil)
d:declare("dname", tq.String | nil)
d:declare("kind", tq.String)
local md = s.D:materialized_as{database = "fixture", table = "DEALS", key = {"ID"}}
md.ID = d.id.key[1]
md.BUYER = d.buyer_id
md.SELLER = d.seller_id
md.BROKER = d.broker_id
md.AMT = d.amt
md.NAME = d.dname
md.KIND = d.kind
dwh.DEALS = md
d:require_storage{from = {dwh.DEALS}}
local buyer = u.id.key[1]:inverse(d.buyer_id):with_namespace(s)
local seller = u.id.key[1]:inverse(d.seller_id):with_namespace(s)
local broker = u.id.key[1]:inverse(d.broker_id):with_namespace(s)
local referrer = u.id.key[1]:inverse(u.referrer_id):with_namespace(s)
local ucountry = c.id.key[1]:inverse(u.country_id):with_namespace(s)
local out = s.D:with_namespace(O)
out.identifier = d.did
s.V = tq.dimension{key = tq.Integer}
local v = s.V:with_namespace(s)
v.vid = v.id.key[1]
v:declare("vname", tq.String | nil)
v:declare("vscore", tq.Integer | nil)
local mv = s.V:materialized_as{database = "fixture", table = "USERS", key = {"ID"}}
mv.ID = v.id.key[1]
mv.NAME = v.vname
mv.SCORE = v.vscore
mv.COUNTRY = tq.unused
mv.REFERRER = tq.unused
mv:with_inverse(function(r) return r:filter(r.SCORE:gt(15)) end)
dwh.V_USERS = mv
v:require_storage{from = {dwh.V_USERS}}
local pr = tq.product{l = s.U, r = s.V}
local l = pr.l:with_namespace(s)
local r = pr.r:with_namespace(s)
O.Pairs = pr:filter(l.referrer_id:eq(r.vid))
local lref = u.id.key[1]:inverse(l.referrer_id):with_namespace(s)
local rself = u.id.key[1]:inverse(r.vid):with_namespace(s)
local po = O.Pairs:with_namespace(O)
po.lid = l.id.key[1]
po.rid = r.vid
po.lrn = lref.name
po.rn = r.vname
po.rsn = rself.name
po.rsc = rself.score
return po
