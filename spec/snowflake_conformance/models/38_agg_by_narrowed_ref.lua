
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
  {ID = "7", W = 10}, {ID = "abc", W = 20}, {ID = "", W = 30}}}
nb.ID = nb.id.native_id
nb.W = Entry.w
dwh.STRINGS = nb
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local Cat, cat = base("Cat", tq.String, {title = tq.String}, {{ID = "c1", TITLE = "first"}, {ID = "c2", TITLE = "second"}})
local Det, det = base("Det", tq.Integer, {label = tq.String, cid = tq.String | nil}, {
  {ID = 7, LABEL = "seven", CID = "c1"},
  {ID = 9007199254740992, LABEL = "lower", CID = "c2"},
  {ID = 9, LABEL = "nine"}})
det.cat = cat.id:inverse(det.cid)
local d = s.Entry:case{{Entry.id:is(numeric_key), det.id:inverse(Entry.id.native_id)}}
local img = d.cat:image{"cat"}
img.cnt = s.Entry:count{by = d.cat}
img.w = Entry.w:sum{by = d.cat}
img.title = img.cat.title
return img
