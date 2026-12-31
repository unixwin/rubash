# Read into a single readonly destination
declare -r a=old
read -r a <<< 'new after'
echo "$?/$a"
