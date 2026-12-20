local fields = tq.namespace("implicit_literal_tag_fields")
local storage = tq.file_namespace("storage")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, storage)
local Fact, row = base("Fact", tq.Integer, {native=tq.Integer, text=tq.String}, {
  {ID=1, NATIVE=7, TEXT="7"}, {ID=2, NATIVE=7, TEXT="7"},
  {ID=3, NATIVE=7, TEXT="7"}, {ID=4, NATIVE=7, TEXT="7"},
})
local integer = tq.tuple{source=row.id.key[1]:literal("integer",tq.String), value=row.native}
local text = tq.tuple{source=row.id.key[1]:literal("text",tq.String), value=row.text}
local key = Fact:case{{row.id.key[1]:lte(2),integer}, default=text}
local output = Fact:with_namespace(tq.file_namespace("output"))
output.identifier = row.id.key[1]
output.key = key
output.count = Fact:count{by=key}:at(key)
return output
