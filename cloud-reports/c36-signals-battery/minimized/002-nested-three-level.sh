trap echo 23
trap 'kill -23 $$' 28
trap 'kill -28 $$' 10
kill -10 $$
:
echo x
