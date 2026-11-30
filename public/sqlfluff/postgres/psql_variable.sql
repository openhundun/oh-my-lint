\prompt 'From Member #: ' m1
\prompt 'To Member #: ' m2
\prompt 'Charge Account #: ' a

select 'from' as direction, users.email, rona_mms_charge_accounts.account_number
from memberships
join users on users.id = memberships.user_id
left join rona_mms_charge_accounts on users.id = rona_mms_charge_accounts.customer_id
where (
    1 = 1
    and memberships.code = (:m1)::text
    and rona_mms_charge_accounts.account_number = lpad((:a)::text, 10, '0')
);

\prompt 'From Member #: ' m1
\prompt 'To Member #: ' m2
\prompt 'Charge Account #: ' a

SELECT
  'from' AS direction,
  users.email,
  rona_mms_charge_accounts.account_number
FROM memberships
JOIN users ON users.id = memberships.user_id
LEFT OUTER JOIN rona_mms_charge_accounts ON users.id = rona_mms_charge_accounts.customer_id
WHERE memberships.code = :'m1'
                          AND rona_mms_charge_accounts.account_number = lpad(:'a', 10, '0');
