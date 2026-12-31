trap 'echo single; trap - URG' URG
kill -URG $$
kill -URG $$
echo resumed
