local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second, Third, Deleted = State(1), State(2), State(3), State("deleted")
local rows = {
  {{ID = 1, REVISION = 1, AMOUNT = 10}},
  {{ID = 1, REVISION = 2, AMOUNT = 20}, {ID = 2, REVISION = 1, AMOUNT = 21}},
  {{ID = 1, REVISION = 3, AMOUNT = 30}}}
for index, Branch in ipairs{First, Second, Third} do
  Branch:declare("amount", tq.Integer)
  local t = tq.catalog{schema = Branch, rows = rows[index]}
  t.ID = Branch.key.id.key[1]
  t.REVISION = Branch.revision
  t.AMOUNT = Branch.amount
  dwh["BRANCH_" .. index] = t
end
local d = tq.catalog{schema = Deleted, rows = {{ID = 1, REVISION = 4}}}
d.ID = Deleted.key.id.key[1]
d.REVISION = Deleted.revision
dwh.DELETED = d
-- Early and Late share the second branch and neither contains the other.
-- One namespace still holds `amount` of both: with the branch declarations
-- they are carriers of one property. Each history reads its own projection.
s.Early = tq.one_of{First, Second, Deleted}
s.Late = tq.one_of{Second, Third, Deleted}
local O = tq.file_namespace("output")
local out = s.Late:with_namespace(O)
out.key = s.Late.key.id.key[1]
out.revision = s.Late.revision
out.amount = s.Late.amount
return out
