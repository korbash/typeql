local fields = tq.namespace("reference_kind_fields")
tq.use(fields)
tq.set_default_namespace(fields)
local base = tq.use("probe_support").build(fields, tq.file_namespace("storage"))

tq.namespace("reference_kind_probes").build = function(different_keys)
  local _, customer = base("Customer", tq.Integer, {}, {{ID = 1}})
  local account_type = tq.Integer
  local accounts = {{ID = 1}}
  if different_keys then
    account_type = tq.Number
    accounts[2] = {ID = 1.25}
  end
  local _, account = base("Account", account_type, {}, accounts)
  local Sale, row = base("Sale", tq.Integer, {target = tq.Integer}, {
    {ID = 1, TARGET = 1}, {ID = 2, TARGET = 1}, {ID = 3, TARGET = 1},
  })
  local level = row.id.key[1]:literal("same", tq.String)
  local customer_key = tq.tuple{party = customer.id.key[1]:inverse(row.target), level = level}
  local account_key = tq.tuple{party = account.id.key[1]:inverse(row.target), level = level}
  local key = Sale:case{{row.id.key[1]:lte(2), customer_key}, default = account_key}
  local out = Sale:with_namespace(tq.file_namespace("output"))
  out.identifier = row.id.key[1]
  out.total = Sale:count{by = key}:at(key)
  return out
end
