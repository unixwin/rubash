# Distinguish an empty element, a hole and an absent zeroth element
typeset -a grid=([3]='' [5]=full)
echo "${grid-none}:${grid[3]+yes}:${grid[4]+yes}:${#grid[@]}"
