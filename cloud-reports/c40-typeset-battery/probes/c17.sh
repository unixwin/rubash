# Check folding of high bytes in the C locale
declare -u bytes=$'k\303\251y'
printf '%s' "$bytes"
