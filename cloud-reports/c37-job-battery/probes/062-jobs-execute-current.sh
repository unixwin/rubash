set -m
sleep 2 &
jobs -x test %% = "$!"
