local expect=require('spec.support')
describe('SDK runtime package',function()
  it('uses the embedded worker contract',function()
    local host=require('typeql._host')
    expect.equal(host.abi,27)
    expect.equal(package.cpath,'')
  end)
  it('keeps debug, package and the native host out of model code',function()
    -- SDK specifications are trusted white-box tests; model modules are not.
    local sandbox=require('typeql.lsp.sandbox')
    local env=sandbox.environment()
    local function cause(fn,...)
      local ok,err=pcall(fn,...)
      expect.equal(ok,false)
      -- Strip only the chunk:line location (a file path); the cause is compared exactly.
      return tostring(err):match('^.-:%d+: (.*)$')
    end
    expect.equal(cause(function() return env.debug end),'undeclared global debug')
    expect.equal(cause(function() return env.package end),'undeclared global package')
    for _,name in ipairs{'typeql','typeql.native','typeql._host','typeql.json','debug','package'} do
      expect.equal(cause(env.require,name),'require is unavailable in TypeQL model files; use tq.use for exported functions')
    end
    expect.equal(select(2,env.load(string.dump(function() end),'dump','b')),"attempt to load a binary chunk (mode is 't')")
  end)
end)
