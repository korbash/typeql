local tq = require('typeql')
local expect = require('spec.support')

describe('Unit', function()
  it('keeps unit distinct from null, false, zero and the empty string', function()
    expect.equal(tq.value(tq.Unit,'unit'), tq.unit)
    for _, value in ipairs{false, 0, '', tq.unit} do
      expect.equal(tq.witness(value), tq.unit)
    end
    expect.equal(tq.witness(nil), nil)
  end)
end)
