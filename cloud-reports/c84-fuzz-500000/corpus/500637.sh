a=(A 'b c' a)
n=1
shopt -s globstar
printf '%s:' a"${v:-$((${#a[@]}))}"R "$((((n ^ 1) | (3 == n)) & 3))" d/**/a*.* > >(cat)
