-- Physical column names equal to the names a test gives its own columns:
-- a key column ROWS (the count of row_key) and a String(Date) column check
-- (the membership column of value_type).
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("born", tq.String(tq.Date))
local u = n.User:materialized_as{database = "fixture", table = "RV_N_USERS"}
u.ROWS = User.id
u.check = User.born
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id
w.NOTES = notes
return n.Note
