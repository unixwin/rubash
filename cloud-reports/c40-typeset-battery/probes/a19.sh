# Reinitialize an array using an expansion of its old values
declare -a pile=(a 'b b')
declare -a pile=(z "${pile[@]}")
printf '<%s>\n' "${pile[@]}"
