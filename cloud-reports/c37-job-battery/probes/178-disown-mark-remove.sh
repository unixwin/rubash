set -m
sleep 2 &
sleep 3 &
disown -h %%
disown %%
jobs -p | wc -l
