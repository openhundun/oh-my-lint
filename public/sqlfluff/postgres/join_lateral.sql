select tbl1.id
from tbl1
join tbl2 on tbl1.id = tbl2.id;

select tbl1.id
from tbl1
join lateral(select * from tbl2) as foo on tbl1.id = foo.id;

select tbl1.id
from tbl1
full join lateral(select * from tbl2) as tbl2 on tbl1.id = tbl2.id
cross join tbl3
left join lateral(select * from tbl4) as tbl4 on tbl1.id = tbl4.id;

select x.num, d.id
from tbl1 as d, lateral(
    values
    (0),
    (1)
) as x (num);

select m.name as mname, pname
from manufacturers as m, lateral get_product_names(m.id) as pname;

select m.name as mname, pname
from manufacturers as m
left join lateral get_product_names(m.id) as pname on true;

select x.num from lateral(
    values
    (0),
    (1)
) as x (num);
