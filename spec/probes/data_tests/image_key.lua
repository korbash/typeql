-- A stored image of a tuple key: its row key is the pair of stored
-- projections (BUYER, CHANNEL), and a tuple with a NULL component is a value
-- of the key: two equal such tuples repeat it.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
tq.set_default_namespace(n)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", tq.Integer)
Deal:declare("channel", tq.String | nil)
Deal:declare("amount", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "DT_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER = Deal.buyer
d.CHANNEL = Deal.channel
d.AMOUNT = Deal.amount
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local key = tq.tuple{buyer = Deal.buyer, channel = Deal.channel}
local Pairs = key:image()
Pairs.deals = n.Deal:count{by = key}
n.Pairs = Pairs
local p = n.Pairs:materialized_as{database = "fixture", table = "DT_PAIRS"}
p.BUYER = p.buyer
p.CHANNEL = p.channel
p.DEALS = p.deals
w.PAIRS = p
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
