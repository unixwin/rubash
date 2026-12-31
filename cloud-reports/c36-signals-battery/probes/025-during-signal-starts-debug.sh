trap 'trap "echo trace" DEBUG; echo handler' URG
kill -URG $$
echo user
trap - DEBUG
