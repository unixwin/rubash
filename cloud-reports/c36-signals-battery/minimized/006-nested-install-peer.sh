trap 'trap echo 23;kill -23 $$' 28
kill -28 $$
echo x
