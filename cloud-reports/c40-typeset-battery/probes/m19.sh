# Replace all entries by a new compound value
typeset -A desk=([old]=v)
desk=([new]=w)
echo "${desk[old]-gone}:${desk[new]}"
