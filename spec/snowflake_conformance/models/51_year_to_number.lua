local tq = require('typeql')
local s, dwh = tq.namespace('s'), tq.namespace('dwh')
tq.use(s)
local base = require('support')(s, dwh)
local D, d = base('Years', tq.Integer, {year = tq.Year | nil}, {
  {ID = 1, YEAR = '2026-01-01'},
  {ID = 2, YEAR = '1999-01-01'},
  {ID = 3},
})
local out = D:with_namespace(tq.file_namespace('output'))
out.id = d.id
out.year_number = d.year:to_number()
return out
