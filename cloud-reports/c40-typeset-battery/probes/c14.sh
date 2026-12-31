# Capture substitution output in a lowercase variable
declare -l msg
msg=$(printf 'Hi\nBYE\n')
printf '%s\n' "$msg"
