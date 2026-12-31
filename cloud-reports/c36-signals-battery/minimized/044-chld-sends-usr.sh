trap echo 10
trap 'kill -10 $$;echo x' 17
sh
