trap 'printf 1; trap "printf 2" SIGURG' URG
kill -23 $$
kill -URG $$
echo end
