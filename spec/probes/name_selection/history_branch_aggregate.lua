local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second, Bad, Deleted = State(1), State(2), State("error"), State("deleted")
First:declare("amount", tq.Integer)
First:declare("tag", tq.String)
Second:declare("amount", tq.Integer | nil)
Second:declare("tag", tq.Integer)
Bad:declare("amount", tq.Integer | nil)
Deleted.gone = true
Second.half = Second.amount / 2
s.Past = tq.one_of{First, Second, Bad, Deleted}
local Past = s.Past
local t = tq.catalog{schema = Past, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, AMOUNT = 10, TAG = "a"},
  {ID = 1, REVISION = 2, VERSION = 2, AMOUNT = 20, TAG = 7},
  {ID = 1, REVISION = 3},
  {ID = 2, REVISION = 1, VERSION = -2, AMOUNT = 5},
  {ID = 3, REVISION = 5, VERSION = 2, TAG = 9},
  {ID = 4, REVISION = 1, VERSION = 1, AMOUNT = 0, TAG = "d"},
  {ID = 4, REVISION = 2, VERSION = -2}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.AMOUNT = Past.amount
t.TAG = Past.tag
dwh.PAST = t
local O = tq.file_namespace("output")
s.Seconds = Past:filter(Past:is(Second))
local Keys = s.Seconds.key:image()
Keys.n = s.Seconds:count{by = s.Seconds.key}
Keys.total = s.Seconds.amount:sum{by = s.Seconds.key}
Keys.half = s.Seconds.half:sum{by = s.Seconds.key}
return Keys
