
local recover = tq.use('fixture_reverse_source').build
tq.use('sql.decoded_union.schema', {only={'identifier'}})
tq.use('sql.nominal_identity.schema', {only={'identifier'}})
tq.use('sql.sample.schema', {only={'identifier'}})

















for _, mode in ipairs {'plain', 'filtered', 'archive'} do
  local namespace = 'sql.reverse_' .. mode
  local Event = recover(namespace, mode, true)
  local queries = tq.namespace(namespace .. '.queries')
  queries.events = Event
  queries.count = tq.Unit
  local count = tq.Unit:with_namespace(tq.namespace(namespace .. '.count'))
  count.value = Event:count()
end

return tq.Unit
