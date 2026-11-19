local expect = require("spec.native_support")
local tq = require("typeql")

describe("Semantic SQL compiler", function()
  it("preserves the level of nested cube subtotals", function()
    local Reading=require('spec.cube_support')('per_sensor')
    local by={site=Reading.country:cube(),sensor=Reading.sensor}
    local measures=tq.file_namespace('sensor_counts')
    local Rows=tq.cube{namespace=measures,by=by,metrics={readings=Reading:count{by=by}}}
    local groups=Rows.with_namespace(measures)
    local selected=Rows:filter(groups.site:is()).with_namespace(measures)
    local total=tq.Unit.with_namespace(tq.file_namespace('all_sites'))
    total.sensors=selected:count()
    total.repeat_sensors=selected.readings:gte(2):sum()
    local sql=tq.compile_sql(total)
    expect.contains(sql, "CUBE(")
    expect.contains(sql, "GROUPING(")
    expect.contains(sql, "IS NULL")
    expect.contains(sql, "COUNT(1)")
  end)

end)
