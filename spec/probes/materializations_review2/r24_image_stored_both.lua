local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.COUNTRY = User.country
w.USERS = u0
User:require_storage{from = {w.USERS}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("amount", tq.Number)
Deal:declare("kind", tq.String)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id
d0.AMOUNT = Deal.amount
d0.KIND = Deal.kind
w.DEALS = d0
Deal:require_storage{from = {w.DEALS}}
local K = Deal.kind:image{"kind"}
K.total = Deal.amount:sum{by = Deal.kind}
K.cnt = n.Deal:count{by = Deal.kind}
n.Kinds = K
local Kinds = n.Kinds:with_namespace(n)
local ka = n.Kinds:materialized_as{database = "fixture", table = "RV2_KINDS"}
ka.KIND = Kinds.kind
ka.TOTAL = Kinds.total
ka.CNT = Kinds.cnt
w.K_A = ka
local kb = n.Kinds:materialized_as{database = "fixture", table = "RV2_KINDS_B"}
kb.KIND = Kinds.kind
kb.TOTAL = Kinds.total
kb.CNT = Kinds.cnt
w.K_B = kb
n.Kinds:require_storage{from = {w.K_B, w.K_A}}
return n.Kinds:with_namespace(n)
