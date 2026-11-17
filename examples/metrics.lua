local tq = require('typeql')
local report = tq.namespace('example_report')
tq.set_default_namespace(report)
-- Imports belong to the definition file, including its helper functions.
local source = tq.use('example', { only = { 'amount' }, rename = { amount = 'raw_amount' } })
local Item = source.Item
--- Twice the item's original amount.
Item.double_amount = Item.raw_amount * 2
Item.adjusted_amount = Item.with_namespace(source).amount * 2 + 1
local M = {}
function M.amount(row)
  return row.raw_amount
end
return M
