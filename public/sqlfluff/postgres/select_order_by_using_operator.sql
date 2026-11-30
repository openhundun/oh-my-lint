select * from t order by a using <;

select * from t order by a using >;

select *
from t
order by a using < nulls first, b using >;

select * from t order by a using operator (pg_catalog. < );

select * from t order by a using operator (myschema.<<<);
