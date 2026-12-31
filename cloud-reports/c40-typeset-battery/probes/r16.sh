# Grow a readonly indexed array by compound append
typeset -ar pathlist=(a)
pathlist+=(b c)
echo "$?:${#pathlist[@]}"
