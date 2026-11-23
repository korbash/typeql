local null = require('typeql.json').null
return {
  tables={
    {database='fixture',name='Events',fields={{name='id',kind='number'},{name='label',kind='string'},{name='amount',kind='number'}},
     rows={{id=1,label='a',amount=1},{id=2,amount=2}}},
    {database='fixture',name='Flags',fields={{name='enabled',kind='boolean'}},rows={{enabled=false},{enabled=true}}},
  },
  queries={
    {selector='sql.products.named_tuple_projections',expected={
      {amount=1,next_amount=2},{amount=2,next_amount=3},
    }},
    {selector='sql.products.positional_tuple_projections',expected={
      {first=3,second=1},{first=4,second=2},
    }},
    {selector='sql.products.grid',expected={
      {label='a',amount=1,enabled=false,double=2},{label='a',amount=1,enabled=true,double=2},
      {label=null,amount=2,enabled=false,double=4},{label=null,amount=2,enabled=true,double=4},
    }},
    {selector='sql.products.nested',expected={
      {amount=1,flag=false,tag='x'},{amount=1,flag=false,tag='y'},
      {amount=1,flag=true,tag='x'},{amount=1,flag=true,tag='y'},
      {amount=2,flag=false,tag='x'},{amount=2,flag=false,tag='y'},
      {amount=2,flag=true,tag='x'},{amount=2,flag=true,tag='y'},
    }},
  },
}
