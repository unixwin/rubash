trap echo 10
trap 'echo x' 12
trap 'kill -12 $$;kill -10 $$' 1
kill -1 $$
:
