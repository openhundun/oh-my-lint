create statistics s3(ndistinct) on date_trunc('month', a), date_trunc('day', a) from t3;
create statistics my_statistic(dependencies) on foo, bar from baz;
create statistics if not exists s3(ndistinct, mcv, dependencies) on date_trunc('month', a), date_trunc('day', a) from t3;
