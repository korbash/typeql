local expect=require('spec.support')
local S=require('typeql.lsp.sandbox')
describe('LSP capabilities',function()
  it('rejects undeclared globals while preserving local and declared nil in both environments',function()
    local enabled=S.enabled
    local ok,failure=xpcall(function()
      for _,restricted in ipairs{false,true} do
        S.enabled=function() return restricted end
        local env=S.environment(require)
        expect.raises_exact('strict.lua:1: undeclared global misspelled',function() return assert(load('return misspelled','@strict.lua','t',env))() end)
        expect.equal(assert(load('declared=nil; local value=nil; assert(declared==nil and value==nil); declared=1; declared=nil; return declared','@strict.lua','t',env))(),nil)
        expect.equal(assert(load('return math.abs(-2), select("#",nil,false,nil)','@strict.lua','t',env))(),2)
        local other=S.environment(require)
        expect.raises_exact('./spec/lsp_sandbox_spec.lua:14: undeclared global declared',function() return other.declared end)
      end
    end,debug.traceback)
    S.enabled=enabled;if not ok then error(failure,0) end
  end)
  it('passes standard require arguments to project module loaders',function()
    local paths=require('typeql.paths')
    local definitions=require('typeql.runtime.definitions')
    local path=paths.absolute('spec/fixtures/module_arguments.lua')
    local ok,failure=xpcall(function()
      local session=require('typeql.lsp.session').new()
      local value=session.module('spec.fixtures.module_arguments')
      expect.equal(value.name,'spec.fixtures.module_arguments')
      expect.equal(value.path,path)
    end,debug.traceback)
    definitions.set_module_loader(nil)
    if not ok then error(failure,0) end
  end)
  it('keeps saved module globals isolated and blocks process, native module and write access',function()
    local enabled=S.enabled;S.enabled=function() return true end
    local ok,failure=xpcall(function()
      local env=S.environment(function(name) S.allow_module(name,nil);return require(name) end)
      expect.equal(env._G,env)
      expect.raises_exact('./spec/lsp_sandbox_spec.lua:37: undeclared global debug',function() return env.debug end)
      expect.raises_exact('./spec/lsp_sandbox_spec.lua:38: undeclared global package',function() return env.package end)
      expect.raises_exact('./spec/lsp_sandbox_spec.lua:39: undeclared global getmetatable',function() return env.getmetatable end)
      expect.equal(env.os.execute,nil)
      expect.equal(env.io.popen,nil)
      expect.equal(pcall(env.io.open,'should-never-exist','w'),false)
      expect.equal(pcall(env.require,'typeql.native'),false)
      expect.equal(pcall(env.require,'socket'),false)
      -- Mutating a module's library must not alter the module guard or host.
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
