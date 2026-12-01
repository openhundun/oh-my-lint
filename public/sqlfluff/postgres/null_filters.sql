select
    nullable_field is null as standard_is_null,
    nullable_field isnull as non_standard_is_null,
    nullable_field is not null as standard_not_null,
    nullable_field notnull as non_standard_not_null
from t_test
where (
    1 = 0
    or nullable_field is null
    or nullable_field isnull
    or nullable_field is not null
    or nullable_field notnull
);
