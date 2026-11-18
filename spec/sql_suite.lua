-- Independent SQL mechanics, owned by the SDK.
return {
 sample=require('spec.sql_fixtures')(),
 set_union=require('spec.set_union_sql_fixtures')(),
 money=require('spec.money_sql_fixtures')(),
 -- The saved asof fixture runs in declarations_api through explicit bindings.
 imports=require('spec.import_sql_fixtures')(),
 products=require('spec.product_sql_fixtures')(),
 normalization=require('spec.normalization_sql_fixtures')(),
 constants=require("spec.constants_sql_fixtures")(),
 finite_actors=require('spec.finite_actor_sql_fixtures')(),
 reverse_sources=require('spec.reverse_sources_fixture')(),
 reverse_sources_filtered=require('spec.reverse_sources_fixture')('filtered'),
 reverse_sources_archive=require('spec.reverse_sources_fixture')('archive'),
}
