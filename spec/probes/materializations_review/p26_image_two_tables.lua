local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.UID = tq.unused
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
Deal:declare("kind", tq.String)
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.NOTE = Deal.note
d.KIND = Deal.kind
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local K = Deal.kind:image{"kind"}
K.total = Deal.amount:sum{by = Deal.kind}
K.cnt = n.Deal:count{by = Deal.kind}
n.Kinds = K
local Kinds = n.Kinds:with_namespace(n)
local a = n.Kinds:materialized_as{database = "fixture", table = "MR_KIND_TOTALS"}
a.KIND = Kinds.kind
a.TOTAL = Kinds.total
w.A_TOTALS = a
local b = n.Kinds:materialized_as{database = "fixture", table = "MR_KIND_COUNTS"}
b.KIND = Kinds.kind
b.CNT = Kinds.cnt
w.B_COUNTS = b
n.Kinds:require_storage{from = {w.A_TOTALS, w.B_COUNTS}}
return n.Kinds:with_namespace(n)
