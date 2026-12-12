local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
local c = tq.catalog{schema = n.User, rows = {{ID = 1, NAME = "ann"}, {ID = 2, NAME = "bob"}, {ID = 3}, {ID = 4, NAME = "dan"}}}
c.ID = User.id
c.NAME = User.name
w.A_CATALOG = c
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.UID = tq.unused
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.A_CATALOG, w.USERS}}
local o = n.User:with_namespace(O)
o.id = User.id
o.country = User.country
o.name = User.name
return o
