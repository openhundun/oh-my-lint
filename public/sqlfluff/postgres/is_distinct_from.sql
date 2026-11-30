select null is distinct from true;
select null is not distinct from true;

select a is distinct from as b from t;
select a is not distinct from as b from t;

select distinct a is distinct from as b from t;

select a, b is distinct from as c, d from t;

select a is distinct from b into new_t from t;

select a is
distinct from as b from t;
select a is  not distinct from as b from t;

select a from t where (a is distinct from b);
select a from t where (a is not distinct from b);
