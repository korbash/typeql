local tq = require('typeql')
local report = tq.namespace('example_report')
-- Import names belong to this whole file, including functions defined here.
tq.use('example', { only = { 'amount' }, rename = { amount = 'raw_amount' } })

local Item = tq.import('example', 'Item')
--- Twice the item's original amount.
report.double_amount = Item.raw_amount * 2

-- Namespace members are ordinary metric values and can be composed directly.
local raw = tq.namespace('example')
report.adjusted_amount = raw.amount * 2 + 1

local M = {}
function M.amount(row)
  return row.raw_amount
end
return M
