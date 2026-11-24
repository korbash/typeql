-- Three raw sources decoded into one dimension: two sources declare a unique
-- non-null key, the third is keyless. The query filters the decoded facts by
-- a date, like a preview over recent purchases. SQL size and VARIANT joins of
-- this shape are measured by the sql_suite group `three_sources`.
local tq = require('typeql')
local schema = tq.namespace('sql.three_sources.schema')
local Identity = tq.product{source=tq.String, native_id=tq.String}
schema.Purchase = tq.dimension()
local Purchase = schema.Purchase
local purchase = Purchase:with_namespace(schema)
purchase:declare('id', Identity, {inverse=true})
purchase:declare('source', tq.String)
purchase:declare('native_id', tq.String)
purchase:declare('user', tq.String | nil)
purchase:declare('time', tq.Time)
purchase:declare('amount', tq.Number)
purchase:declare('status', tq.String | nil)

local function raw(name, table, key, columns)
  schema[name] = tq.dimension()
  local view = schema[name]:with_namespace(schema)
  if key then view:declare(key, tq.String, {inverse=true}) end
  for _, column in ipairs(columns) do view:declare(column[1], column[2]) end
  return view:materialized_as{database='fixture', table=table}
end
local Gift = raw('GiftCard', 'gift_cards', 'gift_id', {
  {'gift_user', tq.String | nil}, {'robux', tq.Integer}, {'gift_price', tq.Number},
  {'code', tq.String}, {'gift_status', tq.String | nil}, {'gift_created', tq.Time},
  {'gift_updated', tq.Time | nil},
})
local Pass = raw('Superpass', 'superpasses', 'pass_id', {
  {'pass_user', tq.String | nil}, {'months', tq.Integer}, {'pass_price', tq.Number},
  {'pass_status', tq.String | nil}, {'pass_created', tq.Time}, {'renewed', tq.Bool | nil},
  {'pass_note', tq.String | nil},
})
local Withdrawal = raw('Withdrawal', 'withdrawals', nil, {
  {'reference', tq.String}, {'wallet_user', tq.String | nil}, {'withdrawn', tq.Number},
  {'currency', tq.String}, {'withdrawal_status', tq.String | nil},
  {'withdrawn_at', tq.Time}, {'wallet', tq.String | nil}, {'withdrawal_note', tq.String | nil},
})

local fields = {'id', 'source', 'native_id', 'user', 'time', 'amount', 'status'}
local decoded = tq.namespace('sql.three_sources.decoded')
purchase:from({gift=Gift, pass=Pass, withdrawal=Withdrawal}, function(reads)
  local function decode(rows, columns, source, key, values)
    local out = rows:with_namespace(tq.namespace('sql.three_sources.' .. source))
    local raw_row = rows:with_namespace(columns)
    out.id = tq.tuple{source=source, native_id=raw_row[key]}
    out.source = source
    out.native_id = raw_row[key]
    for name, column in pairs(values) do out[name] = raw_row[column] end
    return out
  end
  local gift_rows, pass_rows, withdrawal_rows = reads.gift, reads.pass, reads.withdrawal
  local gift = decode(gift_rows, Gift.columns, 'gift', 'gift_id',
    {user='gift_user', time='gift_created', amount='gift_price', status='gift_status'})
  local pass = decode(pass_rows, Pass.columns, 'pass', 'pass_id',
    {user='pass_user', time='pass_created', amount='pass_price', status='pass_status'})
  local withdrawal = decode(withdrawal_rows, Withdrawal.columns, 'withdrawal', 'reference',
    {user='wallet_user', time='withdrawn_at', amount='withdrawn', status='withdrawal_status'})
  local all = tq.one_of{gift_rows, pass_rows, withdrawal_rows}
  for _, name in ipairs(fields) do
    all[name] = all:case{
      {all:is(gift_rows), gift[name]},
      {all:is(pass_rows), pass[name]},
      {all:is(withdrawal_rows), withdrawal[name]},
    }
  end
  decoded:with_fields_in(decoded).Rows = all
  return decoded.Rows:with_namespace(decoded)
end, {identity='id'})

local output = Purchase:with_namespace(tq.namespace('sql.three_sources.output'))
output.identity_source = purchase.id.source
output.identity_id = purchase.id.native_id
for _, name in ipairs{'source', 'native_id', 'user', 'time', 'amount', 'status'} do
  output[name] = purchase[name]
end
local queries = tq.namespace('sql.three_sources.queries')
local since = tq.value(tq.Time, '2026-01-02T00:00:00Z')
queries.recent = Purchase:filter(purchase.time:gte(since))
queries.count = tq.Unit
local count = tq.Unit:with_namespace(tq.namespace('sql.three_sources.count'))
count.value = queries.recent:count()
