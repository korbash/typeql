
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local numeric_key = tq.product{source = tq.value(tq.String, "number"), native_id = tq.Integer}
local text_key = tq.product{source = tq.value(tq.String, "text"), native_id = tq.String}
s.Entry = tq.dimension{key = tq.Integer}
local Entry = s.Entry:with_namespace(s)
Entry:declare("identifier", numeric_key | text_key)
Entry.w = Entry.id.key[1]
local is_numeric = Entry.identifier.source:eq("number")
local na = tq.catalog{schema = s.Entry:filter(is_numeric), rows = {
  {ID = 7, W = 1}, {ID = 9, W = 2}, {ID = 9007199254740993, W = 3}, {ID = 9007199254740992, W = 4}}}
na.ID = na.identifier.native_id
na.W = Entry.id.key[1]
dwh.NUMBERS = na
local nb = tq.catalog{schema = s.Entry:filter(Entry.identifier.source:eq("text")), rows = {
  {ID = "7", W = 10}, {ID = "07", W = 20}, {ID = "9.5", W = 30}}}
nb.ID = nb.identifier.native_id
nb.W = Entry.id.key[1]
dwh.STRINGS = nb
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local v = s.Entry:case{{Entry.identifier:is(numeric_key), Entry.identifier.native_id}, default = Entry.identifier.native_id:to_number()}
local key = tq.tuple(v, Entry.identifier.source:eq("number"))
local img = key:image{"v", "isnum"}
img.cnt = s.Entry:count{by = key}
local key2 = v
local img2 = key2:image{"v"}
O:with_fields_in(O).Img2 = img2
local o2 = O.Img2:with_namespace(O)
o2.cnt = s.Entry:count{by = v}
return o2
