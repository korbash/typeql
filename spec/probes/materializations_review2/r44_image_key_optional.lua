local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("tier", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.COUNTRY = User.country
w.U_A = u0
local u1 = n.User:materialized_as{database = "fixture", table = "RV2_USER_TIERS", optional = true}
u1.ID = User.id
u1.TIER = User.tier
w.U_OPT = u1
User:require_storage{from = {w.U_A, w.U_OPT}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)

local T = User.tier:image{"tier"}
T.n = n.User:count{by = User.tier}
return T
