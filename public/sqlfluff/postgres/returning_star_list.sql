
insert into t (id, v) values (5, 'x') returning *, id + 1 as next_id;

update t set v = 'y' where id = 1 returning id, *;

delete from t where id = 3 returning *, now();

merge into t using s on t.id = s.id
when matched then update set v = s.v
returning merge_action(), *;

merge into t using s on t.id = s.id
when not matched then insert(id, v) values (s.id, s.v)
returning *, merge_action() as action;

UPDATE t SET v = 'y' WHERE id = 1
RETURNING WITH (OLD AS o) o.v AS old_v, *;
