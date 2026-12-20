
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
  {ID = "7", W = 10}, {ID = "abc", W = 20}, {ID = "", W = 30}}}
nb.ID = nb.identifier.native_id
nb.W = Entry.id.key[1]
dwh.STRINGS = nb
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local Cat, cat = base("Cat", tq.String, {title = tq.String}, {{ID = "c1", TITLE = "first"}, {ID = "c2", TITLE = "second"}})
local Det, det = base("Det", tq.Integer, {label = tq.String, cid = tq.String | nil}, {
  {ID = 7, LABEL = "seven", CID = "c1"},
  {ID = 9007199254740992, LABEL = "lower", CID = "c2"},
  {ID = 9, LABEL = "nine"}})
det.cat = cat.id.key[1]:inverse(det.cid)
local d = s.Entry:case{{Entry.identifier:is(numeric_key), det.id.key[1]:inverse(Entry.identifier.native_id)}}
local img = d.cat:image{"cat"}
img.cnt = s.Entry:count{by = d.cat}
img.w = Entry.w:sum{by = d.cat}
img.title = img.cat.title
return img
