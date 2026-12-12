
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local numeric_key = tq.product{source = tq.value(tq.String, "number"), native_id = tq.Integer}
local text_key = tq.product{source = tq.value(tq.String, "text"), native_id = tq.String}
s.Entry = tq.dimension()
local Entry = s.Entry:with_namespace(s)
Entry:declare("id", numeric_key | text_key, {inverse = true})
Entry:declare("w", tq.Integer)
local is_numeric = Entry.id.source:eq("number")
local na = tq.catalog{schema = s.Entry:filter(is_numeric), rows = {
  {ID = 7, W = 1}, {ID = 9, W = 2}, {ID = 9007199254740993, W = 3}, {ID = 9007199254740992, W = 4}}}
na.ID = na.id.native_id
na.W = Entry.w
dwh.NUMBERS = na
local nb = tq.catalog{schema = s.Entry:filter(Entry.id.source:eq("text")), rows = {
  {ID = "7", W = 10}, {ID = "07", W = 20}, {ID = "9.5", W = 30}}}
nb.ID = nb.id.native_id
nb.W = Entry.w
dwh.STRINGS = nb
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local v = s.Entry:case{{Entry.id:is(numeric_key), Entry.id.native_id}, default = Entry.id.native_id:to_number()}
local key = tq.tuple(v, Entry.id.source:eq("number"))
local img = key:image{"v", "isnum"}
img.cnt = s.Entry:count{by = key}
local key2 = v
local img2 = key2:image{"v"}
O:with_fields_in(O).Img2 = img2
local o2 = O.Img2:with_namespace(O)
o2.cnt = s.Entry:count{by = v}
return o2
