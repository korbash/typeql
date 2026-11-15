local tq = require('typeql')
local example = tq.namespace('example')
tq.use(example)

example.Item = tq.dimension(tq.Number)
local Item = example.Item
example.id = tq.metric(Item, tq.Number, { inverse = true })
example.amount = tq.metric(Item, tq.Number)
example.label = tq.metric(Item, tq.String)
example.next_amount = Item.amount + 1

-- Anonymous intermediate values need no declaration name.
local doubled = Item.amount * 2
example.adjusted = doubled + 1
require('examples.metrics')
return true
