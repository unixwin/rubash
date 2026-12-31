# Apply integer and case flags to an expression naming a lowercase variable
rate=11
declare -iu fee='rate+2'
declare -p fee
