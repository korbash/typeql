-- Two tables over parts of Deal in one physical table: the condition on
-- rows of each is derived from the filter of its stored set (KIND = "a",
-- KIND = "b"); rows of kind "c" are facts of neither. A literal type and
-- tq.NonZeroNumber are checked on the facts.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("kind", a | b)
Deal:declare("amount", tq.NonZeroNumber)
local function part(label, name)
  local rows = n.Deal:filter(Deal.kind:eq(label))
  local t = rows:materialized_as{database = "fixture", table = "DT_PARTS"}
  t.ID = Deal.id.key[1]
  t.KIND = Deal.kind
  t.AMOUNT = Deal.amount
  w[name] = t
  return w[name]
end
Deal:require_storage{from = {part("a", "PART_A"), part("b", "PART_B")}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
