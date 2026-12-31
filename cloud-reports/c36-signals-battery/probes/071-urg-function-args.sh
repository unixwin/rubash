trap 'echo event-"$1"' URG
notify() { kill -URG $$; }
set -- root
notify frame
kill -URG $$
