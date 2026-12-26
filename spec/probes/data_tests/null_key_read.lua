-- The ordinary read of a table whose single key column is declared without
-- NULL: a row with a NULL key is no fact (semantics 5.4).
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("email", tq.String)
local u = n.User:materialized_as{database = "fixture", table = "RV_NK"}
u.ID = User.id.key[1]
u.EMAIL = User.email
w.NK = u
return n.User
