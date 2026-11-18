-- The 5.1 contract is exercised against saved cells and actual SQL rows by
-- app/tests/declarations_api.rs (h_* and d9_binding_runtime_*) and the C.6 unit.
-- Old automatic recovery/result/registry assertions are retired by the explicit
-- contract; retained native identity/inverse cases below belong to 5.4/5.2.
local expect = require('spec.native_support')
local tq = require('typeql')
local fixture = require('spec.reverse_sources_fixture')

describe('Named reverse sources', function()
  it.skip('keeps assigned identity metadata in a scalar interface outside its lexical scope',"step 5: 5.4 retained scalar interface definition/identity DTO outside its lexical scope; saved bindings and composite identity SQL are active", function()
    local f = fixture(nil, false)
    local read = f.tables.old
    local row = f.restore(read, 'old', read.legacy_id, read.recorded_at, read.units / 100)
    local D = require('typeql.dimensions.core')
    local id = row.id
    for _,entry in ipairs(id:interface({values={}}, {semantic=true}).metrics) do
      if entry.name == 'id' then
        expect.equal(tq.type_of(entry.metric), tq.type_of(id))
        expect.equal(entry.definition, D.state(D.state(id).decl).definition)
        return
      end
    end
    error('assigned identity is missing from the scalar interface')
  end)




  -- Named singleton + selected finite catalog now execute in declarations_api:
  -- h_named_table_and_catalog_handles_keep_false_and_null_and_selected_column_names.




end)
