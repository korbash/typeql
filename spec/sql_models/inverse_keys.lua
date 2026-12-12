-- Keys from data: a reference stored as the components of a tuple key, one of
-- which may be null, and a keyed part whose key is null on one row.

local schema = tq.namespace('sql.inverse_keys.schema')
local Key = tq.product{src=tq.value(tq.String, 'p') | tq.value(tq.String, 'a'), nid=tq.String}

-- Parties come from two parts split by the literal of the identity source:
-- a keyed table and an archive. The identity is a tuple of the source tag and
-- the native id.
schema.Party = tq.dimension()
local Party = schema.Party
local party = Party:with_namespace(schema)
party:declare('id', Key, {inverse=true})
party:declare('label', tq.String | nil)
-- An order stores the components of a party key; the native id may be null.
-- The reference is the inverse of the party identity on that tuple: a tuple
-- with a null component or outside the image gives null. (A reference stored
-- as the components of a tuple key is not recovered by rules 2 and 4 yet:
-- logs/T3c/bugs.md T3c-2.)
schema.Order = tq.dimension()
local order = schema.Order:with_namespace(schema)
order:declare('id', tq.String, {inverse=true})
order:declare('party_src', tq.String | nil)
order:declare('party_nid', tq.String | nil)
order.party = party.id:inverse(tq.tuple{src=order.party_src, nid=order.party_nid})
-- The label of the referenced party is a formula, not a stored property.
order.party_label = order.party.label
tq.use(schema)

local dwh = tq.namespace('sql.inverse_keys.dwh')
local p = Party:filter(Party.id.src:eq('p')):materialized_as{database='fixture', table='key_parties', key={'PID'}}
p.PID = p.id.nid
p.PLABEL = p.label
dwh.PARTIES = p
local a = Party:filter(Party.id.src:eq('a')):materialized_as{database='fixture', table='key_archive', key={'AID'}}
a.AID = a.id.nid
a.ALABEL = a.label
dwh.ARCHIVE = a
Party:require_storage{from = {dwh.PARTIES, dwh.ARCHIVE}}

local o = schema.Order:materialized_as{database='fixture', table='key_orders'}
o.OID = o.id
o.OSRC = o.party_src
o.FK = o.party_nid
dwh.ORDERS = o
schema.Order:require_storage{from = {dwh.ORDERS}}

local queries = tq.namespace('sql.inverse_keys.queries')
queries.orders = schema.Order
local order_view = schema.Order:with_namespace(tq.namespace('sql.inverse_keys.orders'))
order_view.id = order.id
order_view.label = order.party_label
order_view.nid = order.party.id.nid
queries.parties = Party
local party_view = Party:with_namespace(tq.namespace('sql.inverse_keys.parties'))
party_view.src = party.id.src
party_view.nid = party.id.nid
party_view.label = party.label
