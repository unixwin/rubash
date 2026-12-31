trap 'echo common' WINCH URG
trap '' WINCH
kill -WINCH $$
kill -URG $$
trap -p URG WINCH
