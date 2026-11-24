local expect=require('spec.support')
describe('SDK runtime package',function()
  it('uses the embedded worker contract',function()
    local host=require('typeql._host')
    expect.equal(host.abi,17)
    expect.equal(package.cpath,'')
  end)
  it('keeps debug, package and the native host out of model code',function()
    -- SDK specifications are trusted white-box tests; model modules are not.
    local sandbox=require('typeql.lsp.sandbox')
    local env=sandbox.environment(function(name) sandbox.model_module(name);return require(name) end)
    local function cause(fn,...)
      local ok,err=pcall(fn,...)
      expect.equal(ok,false)
      -- Strip only the chunk:line location (a file path); the cause is compared exactly.
      return tostring(err):match('^.-:%d+: (.*)$')
    end
    expect.equal(cause(function() return env.debug end),'undeclared global debug')
    expect.equal(cause(function() return env.package end),'undeclared global package')
    for _,name in ipairs{'typeql.native','typeql._host','typeql.runtime.declarations','debug','package','_G'} do
      expect.equal(cause(env.require,name),'module is unavailable to model code: '..name)
    end
    local json=env.require('typeql.json')
    expect.equal(rawequal(json,require('typeql.json')),false)
    expect.equal(json.null,require('typeql.json').null)
    expect.equal(env.require('typeql.json'),json)
    expect.equal(select(2,env.load(string.dump(function() end),'dump','b')),"attempt to load a binary chunk (mode is 't')")
  end)
end)
