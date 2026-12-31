# Write through a three-link chain and inspect its ultimate name
leaf=before
declare -n low=leaf mid=low high=mid
high=after
echo "$leaf/$low/$mid/$high/${!high}"
