trap 'echo;((n++))||kill -10 $$' 10
kill -10 $$
