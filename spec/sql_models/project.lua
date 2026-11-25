local tq = require('typeql')
local recover = require('spec.reverse_source_model_fixture')
require('sample')
require('set_union')
require('constants')
require('products')
require('imports')
require('money')
require('nominal_identity')
require('decoded_union')
require('normalization')
require('finite_actors')
require('three_sources')
require('robux')
require('inverse_keys')
require('image_projection_inverse')
require('row_keys')
require('shapes')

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
