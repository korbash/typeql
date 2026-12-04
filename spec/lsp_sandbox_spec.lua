local expect=require('spec.support')
local S=require('typeql.lsp.sandbox')
describe('Model Lua sandbox',function()
  it('rejects undeclared globals and preserves declared nil',function()
    local env=S.environment()
    local function run(code)
      return assert(load(code,'@strict.lua','t',env))()
    end
    expect.raises_exact('strict.lua:1: undeclared global misspelled',function() run('return misspelled') end)
    expect.equal(run('declared=nil; assert(declared==nil); declared=1; declared=nil; return declared'),nil)
    expect.equal(run('return math.abs(-2)'),2)
  end)
  it('exposes tq and isolates standard tables and global assignments',function()
    local first,second=S.environment(),S.environment()
    local rep,gsub=string.rep,string.gsub
    assert(load([[
      string.rep=function() return 'patched' end
      rawset(string,'gsub',nil)
      rawset(tq,'dimension','patched')
      _G.leaked_global=1
    ]],'@first.lua','t',first))()
    expect.equal(rawget(first.tq,'dimension'),'patched')
    expect.equal(second.string.rep('a',2),'aa')
    expect.equal(('a'):rep(2),'aa')
    expect.equal(string.rep,rep)
    expect.equal(string.gsub,gsub)
    expect.equal(type(second.tq.dimension),'function')
    expect.equal(type(require('typeql').dimension),'function')
    expect.equal(rawget(second,'leaked_global'),nil)
    for _,name in ipairs{'os','io','debug','package','getmetatable','loadfile','dofile'} do
      expect.raises_exact('strict.lua:1: undeclared global '..name,function()
        assert(load('return '..name,'@strict.lua','t',second))()
      end)
    end
  end)
  it('diagnoses attempts to call require',function()
    local env=S.environment()
    for _,name in ipairs{'typeql','typeql.native','debug','another_file'} do
      local ok,message=pcall(env.require,name)
      expect.equal(ok,false)
      assert(tostring(message):find('require is unavailable in TypeQL model files',1,true),message)
    end
  end)
end)
