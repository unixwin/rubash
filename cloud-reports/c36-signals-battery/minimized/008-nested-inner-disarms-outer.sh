trap 'trap 10' 12
trap 'kill -12 $$;trap' 10
kill -10 $$
