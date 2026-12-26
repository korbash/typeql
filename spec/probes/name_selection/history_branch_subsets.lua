local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
local big, late = tq.use("big"), tq.use("late")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second, Deleted = State(1), State(2), State("deleted")
First:declare("amount", tq.Integer)
Second:declare("amount", tq.Integer | nil)
s.First, s.Second, s.Deleted = First, Second, Deleted
s.Past = tq.one_of{First, Second, Deleted}
local Past = s.Past
local t1 = tq.catalog{schema = First, rows = {
  {ID = 1, REVISION = 1, AMOUNT = 10},
  {ID = 3, REVISION = 5, AMOUNT = 0}}}
t1.ID = First.key.id.key[1]
t1.REVISION = First.revision
t1.AMOUNT = First.amount
dwh.FIRST = t1
local t2 = tq.catalog{schema = Second, rows = {
  {ID = 1, REVISION = 2, AMOUNT = 20},
  {ID = 2, REVISION = 1}}}
t2.ID = Second.key.id.key[1]
t2.REVISION = Second.revision
t2.AMOUNT = Second.amount
dwh.SECOND = t2
local t3 = tq.catalog{schema = Deleted, rows = {{ID = 1, REVISION = 3}}}
t3.ID = Deleted.key.id.key[1]
t3.REVISION = Deleted.revision
dwh.DELETED = t3
local O = tq.file_namespace("output")
-- Big lies inside the first branch, so it shares no state with the second
-- one: the definition of `rate` on the second branch cannot apply to it.
s.Big = s.First:filter(s.First.amount:gt(5))
s.First:with_namespace(big).rate = s.First.amount * 2
s.Second:with_namespace(late).rate = 0
local out = s.Big:with_namespace(O)
out.key = s.Big.key.id.key[1]
out.revision = s.Big.revision
out.rate = s.Big.rate
return out
