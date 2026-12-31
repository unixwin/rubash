# Slice a sparse indexed array starting at a missing position
declare -a r=([1]=aa [4]=bb [9]=cc [10]=dd)
printf '[%s]\n' "${r[@]:2:2}"
