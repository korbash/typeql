-- A column of mixed kind (Integer | String(Date)) and a nullable literal
-- union: NULL in a nullable column is no violator of its type.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("v", tq.Integer | tq.String(tq.Date))
User:declare("k", a | b | nil)
local u = n.User:materialized_as{database = "fixture", table = "RV_M_USERS"}
u.ID = User.id
u.V = User.v
u.K = User.k
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id
w.NOTES = notes
return n.Note
