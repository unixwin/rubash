trap echo 12
trap 'kill -12 $$' 10
kill -10 $$
echo x
