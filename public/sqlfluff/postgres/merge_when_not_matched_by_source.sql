
merge into wines w
using wine_stock_changes s
on s.winename = w.winename
when not matched by target and s.stock_delta > 0 then
    insert values (s.winename, s.stock_delta)
when matched and w.stock + s.stock_delta > 0 then
    update set stock = w.stock + s.stock_delta
when not matched by source then
    delete;

merge into target_table t
using source_table s
on t.id = s.id
when matched then
    update set val = s.val
when not matched by source and t.active then
    update set active = false;

merge into t
using s
on t.id = s.id
when not matched by target then
    insert(id, val) values (s.id, s.val)
when not matched by source then
    delete;

merge into t
using s
on t.id = s.id
when not matched by source then
    do nothing;
