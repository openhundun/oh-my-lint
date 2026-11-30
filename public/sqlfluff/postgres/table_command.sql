TABLE t;

TABLE ONLY t;

TABLE public.t *;

TABLE t ORDER BY id LIMIT 5;

TABLE t OFFSET 2 FETCH FIRST 3 ROWS ONLY;

TABLE t FOR UPDATE;

TABLE a UNION TABLE b ORDER BY 1 LIMIT 5;

(table a) union all (table b);

with
x as (table t) table x;

select * from (table t) as sub;

INSERT INTO t2 TABLE t;

create view v as table t;
