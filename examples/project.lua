local tq = require('typeql')
local example = tq.namespace('example')
tq.set_default_namespace(example)
tq.use(example)
example.Item = tq.dimension()
local Item = example.Item
Item:declare('id', tq.Number, { inverse = true })
Item:declare('amount', tq.Number)
Item:declare('label', tq.String)
Item.next_amount = Item.amount + 1
-- Anonymous computed expressions need no publication name.
local doubled = Item.amount * 2
Item.adjusted = doubled + 1
require('examples.metrics')
local storage = tq.namespace('example_storage')
local items = Item:materialized_as{database = 'example', table = 'ITEMS'}
items.ID = Item.id
items.AMOUNT = Item.amount
items.LABEL = Item.label
storage.ITEMS = items
Item:from{storage.ITEMS}
return Item
