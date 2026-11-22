local tq = require('typeql')
local expect = require('spec.support')

describe('Unit', function()
  it('keeps unit distinct from null, false, zero and the empty string', function()
    expect.falsy(rawequal(tq.unit,'unit'))
    for _, value in ipairs{false, 0, '', tq.unit} do
      expect.equal(tq.witness(value), tq.unit)
    end
    expect.equal(tq.witness(nil), nil)
    expect.equal(tq.witness(tq.value(tq.String | nil,nil)), nil)
  end)
end)
