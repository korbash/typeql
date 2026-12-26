local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second = State(1), State(2)
First:declare("amount", tq.Integer)
Second:declare("amount", tq.Integer | nil)
s.Past = tq.one_of{First, Second, State("deleted")}
local Past = s.Past
local t = tq.catalog{schema = Past, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, AMOUNT = 10},
  {ID = 1, REVISION = 2, VERSION = 2, AMOUNT = 20},
  {ID = 1, REVISION = 3},
  {ID = 2, REVISION = 1, VERSION = 2}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.AMOUNT = Past.amount
dwh.PAST = t
s.Gift = tq.dimension{key = tq.Integer}
local Gift = s.Gift
Gift:declare("amount", tq.Integer)
local g = tq.catalog{schema = Gift, rows = {{ID = 1, AMOUNT = 7}, {ID = 5, AMOUNT = 9}}}
g.ID = Gift.id.key[1]
g.AMOUNT = Gift.amount
dwh.GIFT = g
local O = tq.file_namespace("output")
-- The history property (its branch declarations and its projection) is one
-- function, and `amount` of the independent root Gift is another. Their
-- domains are disjoint, so on the union they form one function.
s.Both = Past | Gift
local out = s.Both:with_namespace(O)
out.amount = s.Both.amount
return out
