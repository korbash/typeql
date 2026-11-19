local expect=require('spec.native_support')
local tq=require('typeql')
describe('Lua constants',function()
  it('constructs source-free tuple and pair values',function()
    local tuple=tq.tuple{amount=0,flag=false,note=''}
    local pair=tq.pair(0,false)
    local output=tq.Unit.with_namespace(tq.file_namespace('constant_records'))
    output.tuple=tuple
    output.pair=pair
    expect.truthy(tq.is_metric(tuple.amount))
    expect.truthy(tq.is_metric(pair.right))
  end)

end)
