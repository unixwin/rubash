# Compare indexed and associative listing filters
declare -a c40_a=(q)
declare -A c40_m=([k]=v)
declare -pa | /usr/bin/grep -E '^declare [^ ]+ c40_'
declare -pA | /usr/bin/grep -E '^declare [^ ]+ c40_'
