# Keep case-sensitive keys distinct under uppercase value conversion
declare -Au sizes=([s]=tiny [S]=big)
sizes[s]+=er
echo "${sizes[s]}:${sizes[S]}"
