local tq = require('typeql')
local example = tq.namespace('example')
tq.set_default_namespace(example)
tq.use(example)
example.Item = tq.dimension(tq.Number)
local Item = example.Item
Item:declare('id', tq.Number, { inverse = true })
Item:declare('amount', tq.Number)
Item:declare('label', tq.String)
Item.next_amount = Item.amount + 1
-- Anonymous computed expressions need no publication name.
local doubled = Item.amount * 2
Item.adjusted = doubled + 1
require('examples.metrics')
return Item
