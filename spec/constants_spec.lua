local expect=require('spec.native_support')
local tq=require('typeql')
describe('Lua constants',function()
  it('constructs source-free tuple and pair values',function()
    local tuple=tq.tuple{amount=0,flag=false,note=''}
    expect.falsy(tq.source_of(tuple))
    local pair=tq.pair(0,false)
    expect.falsy(tq.source_of(pair))
  end)

end)
