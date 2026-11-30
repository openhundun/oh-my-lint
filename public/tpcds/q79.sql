select
    c_last_name,
    c_first_name,
    substring(s_city, 1, 30),
    ss_ticket_number,
    amt,
    profit
from
    (
        select
            ss_ticket_number,
            ss_customer_sk,
            store.s_city,
            sum(ss_coupon_amt) as amt,
            sum(ss_net_profit) as profit
        from
            store_sales,
            date_dim,
            store,
            household_demographics
        where (
            1 = 1
            and store_sales.ss_sold_date_sk = date_dim.d_date_sk
            and store_sales.ss_store_sk = store.s_store_sk
            and store_sales.ss_hdemo_sk = household_demographics.hd_demo_sk
            and (household_demographics.hd_dep_count = 6 or household_demographics.hd_vehicle_count > 2)
            and date_dim.d_dow = 1
            and date_dim.d_year in (1999, 1999 + 1, 1999 + 2)
            and (store.s_number_employees between 200 and 295)
        )
        group by
            ss_ticket_number,
            ss_customer_sk,
            ss_addr_sk,
            store.s_city
    ) as ms,
    customer
where ss_customer_sk = c_customer_sk
order by
    c_last_name nulls first,
    c_first_name nulls first,
    substring(s_city, 1, 30) nulls first,
    profit nulls first,
    ss_ticket_number
limit 100;
