# Remove integer mode before a textual append
declare -i sum=3+5
typeset +i sum
sum+=2+1
declare -p sum
