-- Physical column names equal to the names a test gives its own columns:
-- a key column ROWS (the count of row_key) and a String(Date) column check
-- (the membership column of value_type).
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("born", tq.String(tq.Date))
local u = n.User:materialized_as{database = "fixture", table = "RV_N_USERS"}
u.ROWS = User.id.key[1]
u.check = User.born
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
