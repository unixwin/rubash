trap 'trap "echo hot" URG; kill -URG $$; echo set' WINCH
kill -WINCH $$
kill -URG $$
