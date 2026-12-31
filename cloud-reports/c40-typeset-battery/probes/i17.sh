# Use a command substitution as the arithmetic input
declare -i timebox="$(printf '7 * 6')"
echo "$timebox"
