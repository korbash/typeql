-- A column of mixed kind (Integer | String(Date)) and a nullable literal
-- union: NULL in a nullable column is no violator of its type.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("v", tq.Integer | tq.String(tq.Date))
User:declare("k", a | b | nil)
local u = n.User:materialized_as{database = "fixture", table = "RV_M_USERS"}
u.ID = User.id.key[1]
u.V = User.v
u.K = User.k
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
