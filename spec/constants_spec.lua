local expect=require('spec.support')
local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
describe('Lua constants',function()
  it('constructs source-free named and positional tuple values',function()
    local tuple=tq.tuple{amount=0,flag=false,note=''}
    local positional=tq.tuple(0,false)
    local output=tq.Unit:with_namespace(tq.file_namespace('constant_records'))
    output.tuple=tuple
    output.positional=positional
    expect.truthy(symbolic.is_expr(tuple.amount))
    expect.truthy(symbolic.is_expr(positional.right))
  end)

end)
