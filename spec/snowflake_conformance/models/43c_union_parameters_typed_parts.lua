local tq = require("typeql")
local model = tq.namespace("model")
tq.use(model)
local tables = tq.namespace("tables")
local text_key = tq.product{branch = tq.value(tq.String, "text"), native = tq.String}
local number_key = tq.product{branch = tq.value(tq.String, "number"), native = tq.Integer}
model.Row = tq.dimension()
local row = model.Row:with_namespace(model)
row:declare("ref", text_key | number_key, {inverse = true})
row:declare("label", tq.String)
local text = tq.catalog{schema = model.Row:filter(row.ref:is(text_key)), rows = {
  {ID = "alpha", LABEL = "alpha"},
}}
local numbers = tq.catalog{schema = model.Row:filter(row.ref:is(number_key)), rows = {
  {ID = 7, LABEL = "numeric seven"},
}}
text.ID, text.LABEL = text.ref.native, row.label
numbers.ID, numbers.LABEL = numbers.ref.native, row.label
tables.TEXT_IDS, tables.NUMBER_IDS = text, numbers
row:from{tables.TEXT_IDS, tables.NUMBER_IDS}

local key = tq.String:parameter("only_text", "Text key")
local output = tq.file_namespace("output")
output.Rows = model.Row:filter(row.ref.native:eq(key))
local result = output.Rows:with_namespace(output)
result.label = row.label
return result
