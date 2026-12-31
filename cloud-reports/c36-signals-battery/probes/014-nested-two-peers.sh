trap 'printf 1' USR1
trap 'printf 2' USR2
trap 'kill -USR2 $$; printf .; kill -USR1 $$' HUP
kill -HUP $$
echo end
