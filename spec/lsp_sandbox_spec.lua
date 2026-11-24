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
      expect.raises_exact('./spec/lsp_sandbox_spec.lua:40: undeclared global os',function() return env.os end)
      expect.raises_exact('./spec/lsp_sandbox_spec.lua:41: undeclared global io',function() return env.io end)
      expect.equal(pcall(env.require,'typeql.native'),false)
      expect.equal(pcall(env.require,'socket'),false)
      -- Mutating a module's library must not alter the module guard or host.
      local match=string.match
      env.string.match=function() return nil end
      expect.equal(pcall(env.require,'typeql.native'),false)
      expect.equal(string.match,match)
      expect.equal(assert(env.load('return require, _G.require'))(),env.require)
      local chunk=assert(env.load('leaked_global=1; return math.abs(-2)'))
      expect.equal(chunk(),2)
      expect.equal(rawget(_G,'leaked_global'),nil)
    end,debug.traceback)
    S.enabled=enabled
    if not ok then error(failure,0) end
  end)
  it('gives every model module its own standard tables and tq without io or os',function()
    local enabled=S.enabled
    local ok,failure=xpcall(function()
      for _,restricted in ipairs{false,true} do
        S.enabled=function() return restricted end
        local function modules(name) S.model_module(name);S.allow_module(name,package.searchpath(name,package.path));return require(name) end
        local first,second=S.environment(modules),S.environment(modules)
        local rep,gsub=string.rep,string.gsub
        assert(load([[
          string.rep=function() return 'patched' end
          rawset(string,'gsub',nil)
          local tq=require('typeql')
          rawset(tq,'dimension','patched')
          rawset(require('string'),'upper',nil)
          return tq
        ]],'@first.lua','t',first))()
        expect.equal(rawget(first.require('typeql'),'dimension'),'patched')
        expect.equal(second.string.rep('a',2),'aa')
        expect.equal(second.require('string').upper('a'),'A')
        expect.equal(('a'):rep(2),'aa')
        expect.equal(string.rep,rep);expect.equal(string.gsub,gsub)
        expect.equal(type(second.require('typeql').dimension),'function')
        expect.equal(type(require('typeql').dimension),'function')
        expect.equal(rawequal(first.string,second.string),false)
        expect.equal(rawequal(first.coroutine,coroutine),false)
        for _,name in ipairs{'os','io','debug','package','getmetatable','loadfile','dofile'} do
          expect.raises_exact('./spec/lsp_sandbox_spec.lua:83: undeclared global '..name,function() return second[name] end)
        end
        for _,name in ipairs{'os','io'} do
          -- Located at the innermost project frame: the guard call in modules().
          expect.equal(select(2,pcall(second.require,name)),require('typeql.paths').absolute('spec/lsp_sandbox_spec.lua')..':62: module is unavailable to model code: '..name)
        end
      end
    end,debug.traceback)
    S.enabled=enabled
    if not ok then error(failure,0) end
  end)
end)
