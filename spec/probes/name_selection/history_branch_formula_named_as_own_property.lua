local s = tq.namespace("s")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Bad = State(1), State("error")
First:declare("note", tq.String)
Bad:declare("amount", tq.Integer | nil)
-- A property and a formula of one branch under one name.
Bad.amount = 0
s.Past = tq.one_of{First, Bad, State("deleted")}
local Past = s.Past
local dwh = tq.namespace("dwh")
local t = tq.catalog{schema = Past, rows = {{ID = 1, REVISION = 1, VERSION = 1, NOTE = "a"}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.NOTE = Past.note
t.AMOUNT = Past.amount
dwh.PAST = t
local O = tq.file_namespace("output")
local out = Past:with_namespace(O)
out.key = Past.key.id.key[1]
return out
