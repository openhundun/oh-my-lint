
select '{}' is json;
select '[]' is json;
select '"test"' is json;
select 'invalid' is json;

select 'invalid' is not json;
select '{}' is not json;

select '{}' is json object;
select '[]' is json array;
select '"test"' is json scalar;
select '{"a": 1}' is json value;

select '"test"' is not json object;
select '{}' is not json array;
select '[]' is not json scalar;
select 'invalid' is not json value;

select '{"a": 1, "b": 2}' is json with unique keys;
select '{"a": 1, "a": 2}' is json with unique keys;
select '{"a": 1, "b": 2}' is json without unique keys;

select '{"a": 1, "b": 2}' is json object with unique keys;
select '{"a": 1, "a": 2}' is json object with unique keys;
select '{"a": 1, "b": 2}' is json object without unique keys;

select '[]' is not json object with unique keys;
select '[1, 2]' is not json object without unique keys;

select col1 is json, col2 is not json array from table1;
select (case when data is json object then 'valid' else 'invalid' end) from table1;

select * from table1 where data is json;
select * from table1 where config is not json object;
select * from table1 where metadata is json with unique keys;

select (column_name::text) is json from table1;
select coalesce(data, '{}') is json object from table1;
