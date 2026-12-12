local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("uid", tq.String, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.UID = User.uid
u.COUNTRY = User.country
w.USERS = u
local m = n.User:materialized_as{database = "fixture", table = "MR_USER_NAMES"}
m.ID = User.id
m.UID = User.uid
m.NAME = User.name
w.USER_NAMES = m
User:require_storage{from = {w.USERS, w.USER_NAMES}}
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id
a.AMOUNT = Deal.amount
a.BUYER_ID = Deal.buyer.id
w.DEALS = a
Deal:require_storage{from = {w.DEALS}}
n.Probe = tq.dimension()
local Probe = n.Probe:with_namespace(n)
Probe:declare("pid", tq.Integer, {inverse = true})
Probe:declare("k", tq.String)
local p = tq.catalog{schema = n.Probe, rows = {{PID = 1, K = "u1"}, {PID = 2, K = "u3"}, {PID = 3, K = "u9"}}}
p.PID = Probe.pid
p.K = Probe.k
w.PROBES = p
Probe:require_storage{from = {w.PROBES}}
local o = n.Probe:with_namespace(O)
o.k = Probe.k
o.name = User.uid:inverse(Probe.k).name
o.country = User.uid:inverse(Probe.k).country
return o
