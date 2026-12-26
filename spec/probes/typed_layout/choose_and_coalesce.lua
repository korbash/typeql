local fields = tq.namespace("choose_layout_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)
local Fact, fact = base("Fact", tq.Integer, {key=tq.String | nil}, {
  {ID=1, KEY="u"}, {ID=2}, {ID=3, KEY="absent"},
})
local _, name = base("Name", tq.String, {label=tq.String}, {{ID="u", LABEL="Uma"}})
local ref = name.id.key[1]:inverse(fact.key):with_namespace(fields)
local text = tq.tuple{source=fact.id.key[1]:literal("line",tq.String), native_id=ref.label}
local number = tq.tuple{source=fact.id.key[1]:literal("numeric",tq.String), native_id=fact.id.key[1]}
local chosen = Fact:case{{fact.id.key[1]:eq(1),text},{fact.id.key[1]:eq(2),number}}
local value = chosen:coalesce(number)
local out = Fact:with_namespace(tq.file_namespace("output"))
out.identifier = fact.id.key[1]
out.record = value
out.line = Fact:case{{value.source:eq("line"),value.native_id}}
return out
