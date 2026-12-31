trap 'trap "echo next" WINCH' URG
trap 'kill -URG $$; echo now' WINCH
kill -WINCH $$
kill -WINCH $$
