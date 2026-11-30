select 5 # 3;

select B'10101' # B'01110';

select flags # 4 as toggled from settings where (flags # mask) & 1 = 1;

select 5#3;

select lseg '[(0,0),(2,2)]' # lseg '[(0,2),(2,0)]';

select point '(1,2)' ## lseg '[(0,0),(2,0)]';

select 5 operator(pg_catalog.#) 3;

select data #> '{a,b}', data #>> '{a,b}', data #- '{a}' from documents;
