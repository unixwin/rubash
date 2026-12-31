shopt -u array_expand_once
declare -A bins
k=red
bins[red]=5
unset 'bins[$k]'
declare -p bins
