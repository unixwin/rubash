trap '' 10
(trap 10;perl -e'print$SIG{USR1}')&wait
