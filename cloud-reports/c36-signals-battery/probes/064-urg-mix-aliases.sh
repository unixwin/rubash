trap 'echo named' URG
trap 'echo numbered' 23
kill -URG $$
trap - SIGURG
kill -23 $$
