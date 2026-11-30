select count(*) from foo where status = :status;

SELECT count(*)
FROM foo
WHERE status = :'status';

SELECT count(*)
FROM foo
WHERE status = :"status";
