set -m
sleep 2 | cat &
jobs -l >list
awk '{print NF,$NF}' list
