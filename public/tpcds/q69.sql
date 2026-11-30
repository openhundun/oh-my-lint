select
    cd_gender,
    cd_marital_status,
    cd_education_status,
    count(*) as cnt1,
    cd_purchase_estimate,
    count(*) as cnt2,
    cd_credit_rating,
    count(*) as cnt3
from customer as c, customer_address as ca, customer_demographics
where (
    1 = 1
    and c.c_current_addr_sk = ca.ca_address_sk
    and ca_state in ('KY', 'GA', 'NM')
    and cd_demo_sk = c.c_current_cdemo_sk
    and exists (
        select *
        from store_sales, date_dim
        where (
            1 = 1
            and c.c_customer_sk = ss_customer_sk
            and ss_sold_date_sk = d_date_sk
            and d_year = 2001
            and (d_moy between 4 and 4 + 2)
        )
    )
    and (
        not exists (
            select *
            from web_sales, date_dim
            where (
                1 = 1
                and c.c_customer_sk = ws_bill_customer_sk
                and ws_sold_date_sk = d_date_sk
                and d_year = 2001
                and (d_moy between 4 and 4 + 2)
            )
        )
        and not exists (
            select *
            from catalog_sales, date_dim
            where (
                1 = 1
                and c.c_customer_sk = cs_ship_customer_sk
                and cs_sold_date_sk = d_date_sk
                and d_year = 2001
                and (d_moy between 4 and 4 + 2)
            )
        )
    )
)
group by
    cd_gender,
    cd_marital_status,
    cd_education_status,
    cd_purchase_estimate,
    cd_credit_rating
order by
    cd_gender,
    cd_marital_status,
    cd_education_status,
    cd_purchase_estimate,
    cd_credit_rating
limit 100;
