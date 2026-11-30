-- Issue #2480
copy(select my_col from my_table) to '/tmp/dump.csv' with (format csv, header, delimiter '#', encoding 'UTF8');
copy(select * from my_table) to '/tmp/dump.csv' with (format csv, header, delimiter '#', null 'null', quote '"');
copy(select * from my_table) to '/tmp/dump.csv' with (format csv, escape '\', freeze true);
copy(select * from my_table) to '/tmp/dump.csv' with (format csv, escape '\', force_quote(col1, col2));
COPY (Select * From my_table) TO '/tmp/dump.csv' WITH (FORMAT csv, ESCAPE '\', FORCE_QUOTE *);
copy(select * from my_table) to '/tmp/dump.csv' with (format csv, escape '\', force_not_null(col1, col2));
copy(select * from my_table) to '/tmp/dump.csv' with (format csv, escape '\', force_null(col1, col2), freeze false);
copy(select * from my_table) to stdout with (format csv, escape '\', force_null(col1, col2), freeze true);
copy(select * from my_table) to program '/path/to/script' with (format csv, escape '\', force_null(col1, col2), freeze false);
copy(with c as (select 1::int as id) select id from c) to stdout with (format csv, header);
copy my_table(col) to '/tmp/dump.csv';
copy my_table to '/tmp/dump.csv' with (format csv, header true, freeze true, force_null(col1, col2));
copy my_table(col1, col2) to '/tmp/dump.csv' with (format csv, header true);
copy my_table(col1, col2, col3, col4) to program '/path/to/script' with (format csv, header true, freeze);
copy my_table(col1, col2) to stdout;
copy my_table(col1, col2) to stdout with (format csv, header true, freeze false);
copy my_table to stdout with (format csv, header true, freeze true, force_null(col1, col2));

copy my_table from '/tmp/dump.csv';
COPY my_table FROM STDIN;
COPY my_table FROM PROGRAM '/path/to/script';
COPY my_table(col) FROM '/tmp/dump.csv';
COPY my_table(col1, col2, col3) FROM STDIN;
COPY my_table(col1, col2) FROM PROGRAM '/path/to/script';

COPY my_table(col1, col2,col3, col4) FROM PROGRAM '/path/to/script' WITH (FORMAT csv, HEADER true, FREEZE true, FORCE_NULL (col1, col2));
COPY my_table(col1, col2,col3, col4) FROM '/tmp/dump.csv' WITH (FORMAT csv, ESCAPE '\', FORCE_QUOTE *);
COPY my_table FROM STDIN WITH (FORMAT csv, HEADER, DELIMITER '#', ENCODING 'UTF8');
COPY my_table FROM STDIN WITH (FORMAT csv, ESCAPE '\', FORCE_NULL (col1, col2), FREEZE true);
COPY my_table FROM STDIN WITH (FORMAT csv, HEADER, DELIMITER '#', NULL 'null', QUOTE '"', FORCE_QUOTE *);
COPY my_table FROM STDIN WITH (FORMAT csv, HEADER, DELIMITER '#', NULL 'null', QUOTE '"', FORCE_QUOTE *) WHERE col1 = 'some_value';

COPY copy_statement_bug FROM stdin WITH csv header;
COPY my_table FROM STDIN WITH;
COPY my_table FROM STDIN WITH BINARY;
COPY my_table FROM STDIN WITH DELIMITER '#';
COPY my_table FROM STDIN WITH DELIMITER AS '#';
COPY my_table FROM STDIN WITH NULL 'null';
COPY my_table FROM STDIN WITH NULL AS 'null';
COPY my_table FROM STDIN WITH CSV;
COPY my_table FROM STDIN WITH CSV QUOTE '"';
COPY my_table FROM STDIN WITH CSV QUOTE AS '"';
COPY my_table FROM STDIN WITH CSV ESCAPE '\';
COPY my_table FROM STDIN WITH CSV ESCAPE AS '\';
COPY my_table FROM STDIN WITH CSV FORCE NOT NULL col1;
COPY my_table FROM STDIN WITH CSV FORCE NOT NULL col1, col2;

COPY my_table FROM '/tmp/dump.csv' WITH BINARY;
COPY my_table FROM '/tmp/dump.csv' WITH DELIMITER '#';
COPY my_table FROM '/tmp/dump.csv' WITH DELIMITER AS '#';
COPY my_table FROM '/tmp/dump.csv' WITH NULL 'null';
COPY my_table FROM '/tmp/dump.csv' WITH NULL AS 'null';
COPY my_table FROM '/tmp/dump.csv' WITH CSV;
COPY my_table FROM '/tmp/dump.csv' WITH CSV QUOTE '"';
COPY my_table FROM '/tmp/dump.csv' WITH CSV QUOTE AS '"';
COPY my_table FROM '/tmp/dump.csv' WITH CSV ESCAPE '\';
COPY my_table FROM '/tmp/dump.csv' WITH CSV ESCAPE AS '\';

COPY (SELECT * FROM country WHERE country_name LIKE 'A%') TO '/usr1/proj/bray/sql/a_list_countries.copy';
COPY my_table(col1, col2) TO STDOUT;
COPY my_table(col2) TO STDOUT;
COPY my_table(col1, col2) TO STDOUT WITH;
COPY my_table(col1, col2) TO STDOUT WITH BINARY;
COPY my_table(col1, col2) TO STDOUT WITH DELIMITER '#';
COPY my_table(col1, col2) TO STDOUT WITH DELIMITER AS '#';
COPY my_table TO STDOUT WITH NULL 'null';
COPY my_table TO STDOUT WITH NULL AS 'null';

COPY my_table(col1) TO STDOUT WITH CSV;
COPY my_table TO STDOUT WITH CSV HEADER;
COPY my_table TO STDOUT WITH CSV QUOTE '"';
COPY my_table TO STDOUT WITH CSV QUOTE AS '"';
COPY my_table TO STDOUT WITH CSV ESCAPE '\';
COPY my_table(col1, col2) TO STDOUT WITH CSV ESCAPE AS '\';
COPY my_table(col1, col2) TO STDOUT WITH CSV FORCE QUOTE *;
COPY my_table(col1, col2) TO STDOUT WITH CSV FORCE QUOTE (col1, col2);

-- Issue #7696: psql variable placeholders as COPY targets
COPY tmp_table FROM :source;
COPY my_table FROM :source WITH (FORMAT csv, DELIMITER E'\t');
COPY my_table TO :dest WITH (FORMAT csv);
COPY my_table FROM :'fname';
COPY my_table TO :"out";
COPY my_table FROM PROGRAM :'gen_cmd';
COPY my_table TO PROGRAM :dest_cmd;

-- COPY options added in PostgreSQL 15-18
COPY my_table FROM STDIN WITH (FORMAT csv, HEADER MATCH);
COPY my_table FROM STDIN WITH (FORMAT csv, DEFAULT 'default');
COPY my_table FROM STDIN WITH (FORMAT csv, FORCE_NOT_NULL *, FORCE_NULL *);
COPY my_table FROM STDIN WITH (FORMAT csv, ON_ERROR stop);
COPY my_table FROM STDIN WITH (FORMAT csv, ON_ERROR ignore, REJECT_LIMIT 10);
COPY my_table FROM STDIN WITH (FORMAT csv, ON_ERROR ignore, LOG_VERBOSITY verbose);
COPY my_table FROM STDIN WITH (FORMAT csv, ON_ERROR ignore, LOG_VERBOSITY silent);
COPY my_table FROM STDIN WITH (FORMAT csv, LOG_VERBOSITY default);
COPY my_table FROM STDIN WITH (FORMAT csv, ON_ERROR stop, LOG_VERBOSITY verbose);
COPY my_table FROM STDIN WITH (FORMAT csv, HEADER on, FREEZE off);
