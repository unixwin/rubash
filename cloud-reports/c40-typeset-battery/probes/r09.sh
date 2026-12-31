# Read into a readonly first field and a writable second field
declare -r a=old
b=before
read -r a b <<< 'new after'
echo "$?/$a/$b"
