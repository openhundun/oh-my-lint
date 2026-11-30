
select amount_of_honey :: float from bear_inventory;

select amount_of_honey        ::        float from bear_inventory;

select amount_of_honey::    float from bear_inventory;

select amount_of_honey        ::float from bear_inventory;

select amount_of_honey :: time from bear_inventory;

select amount_of_honey :: text from bear_inventory;

select amount_of_honey     :: varchar( 512 ) from bear_inventory;

select amount_of_honey ::        timestamptz from bear_inventory;

select amount_of_honey    ::        timestamp from bear_inventory;

select bi.amount_of_honey
from bear_inventory as bi
left join favorite_cola as fc
    on fc.bear_id ::   varchar(512) = bi.bear_id    ::varchar(512)
where fc.favorite_cola = 'RC Cola';
