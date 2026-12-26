
local seed = tq.use("probe_rows").seed()
local n = tq.namespace('n')
tq.use(n)
tq.set_default_namespace(n)
local dwh = tq.namespace('dwh')
n.Entry = tq.dimension{key = tq.String}
local Entry = n.Entry
local numeric_key = tq.product{source = tq.value(tq.String, 'number'), native_id = tq.Integer}
local text_key = tq.product{source = tq.value(tq.String, 'text'), native_id = tq.String}
Entry:declare('identifier', numeric_key | text_key)
Entry:declare('val', tq.Number | nil)
Entry.label = Entry.id.key[1]
local is_numeric = Entry.identifier.source:eq('number')
local Nums = Entry:filter(is_numeric)
local a = tq.catalog{schema = Nums, rows = seed.NUMERIC_ENTRIES}
a.ID = a.identifier.native_id; a.VAL = a.val; a.LABEL = a.id.key[1]
dwh.NUMBERS = a
local b = tq.catalog{schema = Entry:filter(Entry.identifier.source:eq('text')), rows = seed.TEXT_ENTRIES}
b.ID = b.identifier.native_id; b.VAL = b.val; b.LABEL = b.id.key[1]
dwh.STRINGS = b
Entry:require_storage{from = {dwh.NUMBERS, dwh.STRINGS}}
local v = Entry:with_namespace(tq.file_namespace('o'))
v.x = Entry:case{{Entry.identifier.source:eq('number'), Entry.identifier.native_id + 1}, default = 0}
v.y = Entry:case{{Entry.identifier.source:eq('text'), Entry.identifier.native_id:upper()}}
return v
