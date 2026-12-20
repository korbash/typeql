
local seed = tq.use("probe_rows").seed()
local n = tq.namespace('n')
tq.use(n)
tq.set_default_namespace(n)
local dwh = tq.namespace('dwh')
n.Entry = tq.dimension()
local Entry = n.Entry
local numeric_key = tq.product{source = tq.value(tq.String, 'number'), native_id = tq.String}
local text_key = tq.product{source = tq.value(tq.String, 'text'), native_id = tq.String}
Entry:declare('id', numeric_key | text_key, {inverse = true})
Entry:declare('val', tq.Number | nil)
Entry:declare('label', tq.String)
local is_numeric = Entry.id.source:eq('number')
local Nums = Entry:filter(is_numeric)
local a = tq.catalog{schema = Nums, rows = {{ID="9007199254740993",VAL=1.5,LABEL="n-big"},{ID="7",LABEL="n7"}}}
a.ID = a.id.native_id; a.VAL = a.val; a.LABEL = a.label
dwh.NUMBERS = a
local b = tq.catalog{schema = Entry:filter(Entry.id.source:eq('text')), rows = seed.TEXT_ENTRIES}
b.ID = b.id.native_id; b.VAL = b.val; b.LABEL = b.label
dwh.STRINGS = b
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local v = Entry:with_namespace(tq.file_namespace('o'))
v.peer = Entry.id:inverse(tq.tuple{source='text', native_id=Entry.label:lower()}).val
v.peer2 = Entry:case{{Entry.id.source:eq('number'), Entry.id:inverse(tq.tuple{source='number', native_id=Entry.id.native_id}).label}}
return v
