local tq = require("typeql")
local model = tq.namespace("model")
local tables = tq.namespace("tables")
local branch = tq.value(tq.String, "text") | tq.value(tq.String, "number")
model.Row = tq.dimension()
local row = model.Row:with_namespace(model)
row:declare("ref", tq.product{branch = branch, native = tq.String | tq.Integer}, {inverse = true})
row:declare("label", tq.String)

local is_text = row.ref.branch:eq("text")
local is_number = row.ref.branch:eq("number")
local text = tq.catalog{schema = model.Row:filter(is_text), rows = {
  {ID = "alpha", LABEL = "text alpha"}, {ID = 7, LABEL = "text integer"},
}}
local numbers = tq.catalog{schema = model.Row:filter(is_number), rows = {
  {ID = 7, LABEL = "number seven"}, {ID = "7", LABEL = "number text"},
  {ID = "alpha", LABEL = "wrong branch"}, {ID = 9007199254740992, LABEL = "adjacent"},
  {ID = 9007199254740993, LABEL = "number large"},
}}
text.ID, text.LABEL = row.ref.native, row.label
numbers.ID, numbers.LABEL = row.ref.native, row.label
tables.TEXT_IDS, tables.NUMBER_IDS = text, numbers
row:from{tables.TEXT_IDS, tables.NUMBER_IDS}

local native = tq.String:parameter("native_key", "Stored text key")
local numeric = tq.Number:parameter("numeric_key", "Stored numeric key")
local condition = is_text:and_(row.ref.native:eq(native))
  :or_(is_number:and_(row.ref.native:eq(numeric)))
local output = tq.file_namespace("output")
output.Rows = model.Row:filter(condition)
local result = output.Rows:with_namespace(output)
result.label = row.label
return result
