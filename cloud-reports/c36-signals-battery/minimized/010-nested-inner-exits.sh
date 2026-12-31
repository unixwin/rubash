trap exit 12
trap 'kill -12 $$;echo' 10
kill -10 $$
