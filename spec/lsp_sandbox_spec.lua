local expect=require('spec.support')
local S=require('typeql.lsp.sandbox')
describe('LSP capabilities',function()
  it('keeps draft globals isolated and blocks process, native module and write access',function()
    local enabled=S.enabled;S.enabled=function() return true end
    local ok,failure=xpcall(function()
      local env=S.environment(function(name) S.allow_module(name,nil);return require(name) end)
      expect.equal(env._G,env)
      expect.equal(env.debug,nil)
      expect.equal(env.package,nil)
      expect.equal(env.getmetatable,nil)
      expect.equal(env.os.execute,nil)
      expect.equal(env.io.popen,nil)
      expect.equal(pcall(env.io.open,'should-never-exist','w'),false)
      expect.equal(pcall(env.require,'typeql.native'),false)
      expect.equal(pcall(env.require,'socket'),false)
      -- Mutating the draft's library must not alter the module guard or host.
      local match=string.match
      env.string.match=function() return nil end
      expect.equal(pcall(env.require,'typeql.native'),false)
      expect.equal(string.match,match)
      expect.equal(assert(env.load('return require, _G.os.execute'))(),env.require)
      local chunk=assert(env.load('leaked_global=1; return math.abs(-2)'))
      expect.equal(chunk(),2)
      expect.equal(rawget(_G,'leaked_global'),nil)
    end,debug.traceback)
    S.enabled=enabled
    if not ok then error(failure,0) end
  end)
end)
