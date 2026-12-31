trap 'trap echo 10;kill -10 $$' 10
kill -10 $$
echo x
