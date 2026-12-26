local expect=require('spec.support')
local tq=require('typeql')
describe('Product-valued money and inferred unions',function()
  it('keeps the fact domain through published, renamed, and hidden view metrics',function()
    local schema=tq.file_namespace('price_input')
    schema.A=tq.dimension{key = tq.Number}
    schema.B=tq.dimension{key = tq.Integer}
    local A=schema.A:with_namespace(schema)
    A.identifier = A.id.key[1]
    A:declare('price',tq.Number)
    local formulas=tq.file_namespace('price_formulas')
    local computed=A:with_namespace(formulas)
    computed.price=A.price:to_string()
    computed.extra=A.price*2
    local rename=formulas:rename{extra='double_price'}
    local renamed=A:with_namespace(rename)
    local union=tq.one_of{A,schema.B}:with_namespace(rename)
    expect.raises_exact('no metric extra',function() return renamed.extra end)
    expect.raises_exact('no metric double_price',function() return A.double_price end)
    local filtered=A:filter(A.id.key[1]:eq(1)):with_namespace(rename)
    local dropped=A:with_namespace(formulas:hide{'extra'}:rename{extra='double_price'})
    expect.raises_exact('no metric double_price',function() return dropped.double_price end)
    local hidden=tq.one_of{A,schema.B}:with_namespace(formulas:hide{'price'})
    expect.raises_exact('no metric price',function() return hidden.price end)
  end)
end)
