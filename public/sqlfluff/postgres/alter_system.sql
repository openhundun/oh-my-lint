ALTER SYSTEM SET max_wal_size = '2GB';

ALTER SYSTEM SET work_mem TO '64MB';

ALTER SYSTEM SET shared_buffers = DEFAULT;

ALTER SYSTEM SET max_connections = 200;

ALTER SYSTEM SET search_path = public, pg_catalog;

ALTER SYSTEM RESET max_wal_size;

ALTER SYSTEM RESET ALL;
