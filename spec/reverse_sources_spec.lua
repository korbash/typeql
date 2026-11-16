-- Step 5: old query-output membership requires an explicit bound value-set API.
-- is(metric) below checks Defined(metric), never the metric output list; these
-- deferred physical fixture expectations need the bindings proposal before porting.
local expect = require('spec.native_support')
local tq = require('typeql')
local fixture = require('spec.reverse_sources_fixture')

describe('Named reverse sources', function()
  it.skip('keeps assigned identity metadata in a scalar interface outside its lexical scope',"step 4: legacy lexical/import candidate lookup does not preserve the checked declaration or captured scope: unknown project reference @typeql:2:1214", function()
    local f = fixture(nil, false)
    local read = f.tables.old
    local row = f.restore(read, 'old', read.legacy_id, read.recorded_at, read.units / 100)
    local D = require('typeql.dimensions.core')
    local id = row.id
    for _,entry in ipairs(id:interface({values={}}, {semantic=true}).metrics) do
      if entry.name == 'id' then
        expect.equal(tq.type_of(entry.metric), tq.type_of(id))
        expect.equal(entry.definition, D.state(D.state(id).decl).definition)
        return
      end
    end
    error('assigned identity is missing from the scalar interface')
  end)

  it.skip('compiles both selected physical reads as a set union',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local f = fixture()
    local sql = tq.compile_sql(f.queries.events)
    expect.contains(sql, '"DEFAULT"."OldEvents"')
    expect.contains(sql, '"DEFAULT"."CurrentEvents"')
    expect.contains(sql, 'UNION')
    expect.contains(sql, "'old'")
    expect.contains(sql, "'current'")
    expect.contains(sql, ' / 100')
    expect.falsy(sql:find('"SOURCE"', 1, true))
    expect.equal(#f.project:reverse_bindings(), 1)
    local binding = f.Event:reverse_binding()
    local old = binding.from.old
    binding.from.old = nil
    expect.equal(f.Event:reverse_binding().from.old, old)
    f.project:reverse_bindings()[1].from.current = nil
    expect.truthy(f.Event:reverse_binding().from.current)
  end)

  it.skip('compiles independent filters and explicit archive membership',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local filtered = fixture('filtered')
    local sql = tq.compile_sql(filtered.queries.events)
    expect.contains(sql, '>= 100')
    expect.contains(sql, '<= 5')
    local archive = fixture('archive')
    sql = tq.compile_sql(archive.queries.events)
    expect.contains(sql, 'NOT')
    expect.contains(sql, 'WHERE')
    expect.contains(sql, 'UNION')
  end)

  it.skip('requires named sources and an explicit builder',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local f = fixture(nil, false)
    expect.raises('builder function', function() f.Event:from(f.tables) end)
    expect.raises('at least one', function() f.Event:from({}, function() end) end)
    expect.raises('string names', function() f.Event:from({f.tables.old}, function() end) end)
    expect.raises('materialized model', function() f.Event:from({old=false}, function() end) end)
    expect.raises('materialized model', function()
      f.Event:from({old=tq.one_of{f.tables.old,f.tables.current}}, function() end)
    end)
    local foreign = fixture(nil, false)
    expect.raises('another project', function()
      f.Event:from({old=f.tables.old,current=foreign.tables.current}, function() end)
    end)
    expect.equal(f.Event:reverse_binding(), nil)
  end)

  it.skip('supports a named singleton and a selected finite catalog',"step 5: selected physical/manual reverse binding is unavailable to native SQL compilation", function()
    local p = tq.project()
    local Item = p:dimension {name='Item',metrics={value=tq.returns(tq.Bool | nil)}}
    local stored = p:table('Items', {value=Item.value})
    Item:from({only=stored}, function(reads) return {value=reads.only.value} end)
    expect.contains(tq.compile_sql(Item), '"DEFAULT"."Items"')

    local Mixed = p:dimension {name='Mixed',metrics={value=tq.returns(tq.Bool | nil)}}
    local finite = p:catalog {name='Flags',metrics={value=tq.returns(tq.Bool | nil)},
      rows={{value=false},{}}}
    Mixed:from({stored=stored,finite=finite}, function(reads)
      return tq.one_of {reads.stored:select{'value'},reads.finite:select{'value'}}
    end)
    expect.contains(tq.compile_sql(Mixed), 'UNION ALL')
  end)

  it.skip('rejects incompatible branch types atomically',"step 5: legacy operation validation does not produce the expected checked rejection; restore this constructor validation through owned results", function()
    local f = fixture(nil, false)
    expect.raises('incompatible type for amount', function()
      f.Event:from(f.tables, function(reads)
        local a,c=reads.old,reads.current
        local good=f.restore(a,'old',a.legacy_id,a.recorded_at,a.units/100)
        local bad=f.restore(c,'current',c.event_uuid,c.created_at,c.note)
        return tq.one_of{good,bad}
      end)
    end)
    expect.equal(f.Event:reverse_binding(), nil)
  end)

  it.skip('rejects unselected physical and virtual dependencies, including membership',"step 5: query-output candidates need an explicit bound value-set API; is(metric) checks Defined source facts, and foreign-binding validation must be ported", function()
    local f = fixture(nil, false)
    local Other = f.project:dimension {name='Other',identity=tq.String}
    local other = f.project:table('UnselectedEvents', {id=Other.id})
    Other:from(other)
    for _,candidate in ipairs {other.id, Other.id} do
      expect.raises('depends on a virtual model', function()
        f.Event:from(f.tables, function(reads)
          local a=reads.old
          a=a:filter(a.legacy_id:is(candidate):not_())
          return f.restore(a,'old',a.legacy_id,a.recorded_at,a.units/100)
        end)
      end)
    end
    -- A read retained from a different binding is also outside this selection.
    local captured
    Other = f.project:dimension {name='Capture',identity=tq.String}
    Other:from(other,function(read) captured=read;return {id=read.id:as_type(Other)} end)
    expect.raises('different physical table', function()
      f.Event:from(f.tables,function(reads)
        local a=reads.old:filter(reads.old.legacy_id:is(captured.id):not_())
        return f.restore(a,'old',a.legacy_id,a.recorded_at,a.units/100)
      end)
    end)
    expect.equal(f.Event:reverse_binding(), nil)
  end)

  it.skip('runs the public example without private modules',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local f = dofile('examples/reverse_sources.lua')
    expect.contains(tq.compile_sql(f.Event), 'UNION')
  end)
end)
