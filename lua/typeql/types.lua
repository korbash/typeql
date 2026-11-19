-- Declared shape metadata only. Type inference and operation selection live in Rust.
local sets=require('typeql.dimensions.set')
local M={}
for name,value in pairs{any=sets.any,null=sets.Null,boolean=sets.Bool,number=sets.Number,string=sets.String,
  datetime=sets.Time,date=sets.Date,time=sets.TimeOfDay,month=sets.Month,second=sets.Second,minute=sets.Minute,
  hour=sets.Hour,day=sets.Day,week=sets.Week,quarter=sets.Quarter,year=sets.Year} do M[name]=value end
M.record=sets.builtin('Record',{primitive='record'})
M.pair=sets.builtin('Pair',{primitive='pair'})
return M
