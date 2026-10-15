local expect = require('spec.support')
local paths = require('typeql.paths')
describe('Portable file paths', function()
  it('round trips Unix, Windows drive and UNC file URIs', function()
    for _, pair in ipairs {
      {'/tmp/a b#%.lua', 'file:///tmp/a%20b%23%25.lua'},
      {'C:\\my project\\model.lua', 'file:///C:/my%20project/model.lua'},
      {'\\\\?\\C:\\model.lua', 'file:///C:/model.lua'},
      {'\\\\?\\UNC\\server\\share\\model.lua', 'file://server/share/model.lua'},
    } do
      expect.equal(paths.to_uri(pair[1]), pair[2])
      expect.equal(paths.from_uri(pair[2]), paths.normalize(pair[1]))
    end
    expect.equal(paths.from_uri('file://localhost/tmp/a.lua#L2'), '/tmp/a.lua')
    expect.equal(paths.from_uri('file:///a%00.lua'), nil)
    expect.equal(paths.is_absolute('C:/model.lua'), true)
    expect.equal(paths.is_absolute('C:model.lua'), false)
  end)
end)
