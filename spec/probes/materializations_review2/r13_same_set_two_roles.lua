local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("name", tq.String | nil)
User:declare("manager", n.User | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.MANAGER_ID = User.manager.id
w.U_A = u0
local u1 = n.User:materialized_as{database = "fixture", table = "RV2_USERS_B"}
u1.ID = User.id
u1.NAME = User.name
w.U_B = u1
User:require_storage{from = {w.U_A, w.U_B}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)

local o = n.User:with_namespace(O)
o.id = User.id
o.name = User.name
o.boss = User.manager.name
return o
