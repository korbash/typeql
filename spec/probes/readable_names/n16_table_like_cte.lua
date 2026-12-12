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
u:declare("referrer_id", tq.Integer | nil)
u:declare("score", tq.Integer | nil)
local mu = s.U:materialized_as{database = "fixture", table = "USERS", key = {"ID"}}
mu.ID = u.id
mu.NAME = u.name
mu.COUNTRY = u.country_id
mu.REFERRER = u.referrer_id
mu.SCORE = u.score
dwh.USERS = mu
u:require_storage{from = {dwh.USERS}}
s.C = tq.dimension()
local c = s.C:with_namespace(s)
c:declare("cid", tq.Integer, {inverse = true})
c:declare("cname", tq.String)
c:declare("crows", tq.Integer | nil)
local mc = s.C:materialized_as{database = "fixture", table = "COUNTRIES", key = {"ID"}}
mc.ID = c.cid
mc.NAME = c.cname
mc.ROWS = c.crows
dwh.COUNTRIES = mc
c:require_storage{from = {dwh.COUNTRIES}}
s.D = tq.dimension()
local d = s.D:with_namespace(s)
d:declare("did", tq.Integer, {inverse = true})
d:declare("buyer_id", tq.Integer | nil)
d:declare("seller_id", tq.Integer | nil)
d:declare("broker_id", tq.Integer | nil)
d:declare("amt", tq.Integer | nil)
d:declare("dname", tq.String | nil)
d:declare("kind", tq.String)
local md = s.D:materialized_as{database = "fixture", table = "DEALS", key = {"ID"}}
md.ID = d.did
md.BUYER = d.buyer_id
md.SELLER = d.seller_id
md.BROKER = d.broker_id
md.AMT = d.amt
md.NAME = d.dname
md.KIND = d.kind
dwh.DEALS = md
d:require_storage{from = {dwh.DEALS}}
local buyer = u.id:inverse(d.buyer_id):with_namespace(s)
local seller = u.id:inverse(d.seller_id):with_namespace(s)
local broker = u.id:inverse(d.broker_id):with_namespace(s)
local referrer = u.id:inverse(u.referrer_id):with_namespace(s)
local ucountry = c.cid:inverse(u.country_id):with_namespace(s)
local out = s.D:with_namespace(O)
out.id = d.did
s.L = tq.dimension()
local lk = s.L:with_namespace(s)
lk:declare("lid", tq.Integer, {inverse = true})
lk:declare("lval", tq.Integer | nil)
lk:declare("lfound", tq.Integer | nil)
lk:declare("lkey", tq.Integer | nil)
local ml = s.L:materialized_as{database = "fixture", table = "lookup_keys", key = {"ID"}}
ml.ID = lk.lid
ml.value = lk.lval
ml.found = lk.lfound
ml.key = lk.lkey
dwh.lookup_keys = ml
lk:require_storage{from = {dwh.lookup_keys}}
local f1 = lk.lid:inverse(d.buyer_id):with_namespace(s)
local f2 = lk.lid:inverse(d.seller_id):with_namespace(s)
local f3 = lk.lid:inverse(f1.lkey):with_namespace(s)
out.value = f1.lval
out.found = f2.lval
out.key = f2.lkey
out.lookup_keys = f3.lval
out.f1found = f1.lfound
return out
