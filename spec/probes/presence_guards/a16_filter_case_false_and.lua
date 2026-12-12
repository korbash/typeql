local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.U = tq.dimension()
local u = s.U:with_namespace(s)
u:declare("id", tq.Integer, {inverse = true})
u:declare("name", tq.String | nil)
u:declare("country_id", tq.Integer | nil)
u:declare("score", tq.Integer | nil)
u:declare("utxt", tq.String(tq.Number) | nil)
local mu = s.U:materialized_as{database = "fixture", table = "Q3U", key = {"ID"}}
mu.ID = u.id
mu.NAME = u.name
mu.COUNTRY = u.country_id
mu.SCORE = u.score
mu.TXT = u.utxt
dwh.Q3U = mu
u:require_storage{from = {dwh.Q3U}}
s.C = tq.dimension()
local c = s.C:with_namespace(s)
c:declare("cid", tq.Integer, {inverse = true})
c:declare("cname", tq.String)
c:declare("cflag", tq.Bool | nil)
local mc = s.C:materialized_as{database = "fixture", table = "Q3C", key = {"ID"}}
mc.ID = c.cid
mc.NAME = c.cname
mc["__typeql_present"] = c.cflag
dwh.Q3C = mc
c:require_storage{from = {dwh.Q3C}}
s.D = tq.dimension()
local d = s.D:with_namespace(s)
d:declare("did", tq.Integer, {inverse = true})
d:declare("buyer_id", tq.Integer | nil)
d:declare("seller_id", tq.Integer | nil)
d:declare("amt", tq.Integer | nil)
d:declare("kind", tq.String)
d:declare("txt", tq.String(tq.Number) | nil)
d:declare("ev_id", tq.Integer | nil)
d:declare("dzone", tq.String)
local md = s.D:materialized_as{database = "fixture", table = "Q3D", key = {"ID"}}
md.ID = d.did
md.BUYER = d.buyer_id
md.SELLER = d.seller_id
md.AMT = d.amt
md.KIND = d.kind
md.TXT = d.txt
md.EV = d.ev_id
md.DZONE = d.dzone
dwh.Q3D = md
d:require_storage{from = {dwh.Q3D}}
local buyer = u.id:inverse(d.buyer_id):with_namespace(s)
local seller = u.id:inverse(d.seller_id):with_namespace(s)
local ucountry = c.cid:inverse(u.country_id):with_namespace(s)
local bc = c.cid:inverse(buyer.country_id):with_namespace(s)
local sc = c.cid:inverse(seller.country_id):with_namespace(s)
s.E = tq.dimension()
local e = s.E:with_namespace(s)
e:declare("eid", tq.Integer, {inverse = true})
e:declare("ts", tq.Time | nil)
local me = s.E:materialized_as{database = "fixture", table = "Q3E", key = {"ID"}}
me.ID = e.eid
me.TS = e.ts
me.TS2 = tq.unused
me.ZONE = tq.unused
dwh.Q3E = me
e:require_storage{from = {dwh.Q3E}}
local ev = e.eid:inverse(d.ev_id):with_namespace(s)
local out = s.D:with_namespace(O)
out.id = d.did
s.F = s.D:filter(s.D:case{{buyer.id:is_not(), buyer.name:is_not():and_(d.kind:eq("a"))}, default = false})
out = s.F:with_namespace(O)
out.id = d.did
return out
