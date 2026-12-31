# Combine an index side effect with integer evaluation
j=2
declare -ai line
line[j++]='3*5'
echo "$j:${line[2]}"
