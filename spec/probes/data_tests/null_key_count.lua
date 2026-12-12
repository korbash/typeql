local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("email", tq.String)
local u = n.User:materialized_as{database = "fixture", table = "RV_NK"}
u.ID = User.id
u.EMAIL = User.email
w.NK = u
local r = tq.Unit
tq.set_default_namespace(n)
r.users = n.User:count()
return r
