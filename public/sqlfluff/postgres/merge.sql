merge into t using s on t.id = s.id
when matched then do nothing;

merge into t using s on t.id = s.id
when not matched then do nothing;

merge into t using s on t.id = s.id
when matched and s.flag then do nothing;

merge into t using s on t.id = s.id
when not matched and s.flag then do nothing;

merge into t using s on t.id = s.id
when matched and s.deleted then delete
when matched then update set val = s.val
when not matched then do nothing;
