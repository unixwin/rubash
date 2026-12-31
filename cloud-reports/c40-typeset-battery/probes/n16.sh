# Iterate a nameref over a list of target names
left=0 right=1
declare -n pick
for pick in left right; do pick+=x; done
declare -p left right pick
