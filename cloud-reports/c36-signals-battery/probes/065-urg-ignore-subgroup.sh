trap '' URG
( kill -URG "$BASHPID"; echo survives; trap -p URG )
trap -p URG
