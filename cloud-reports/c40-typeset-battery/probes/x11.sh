# Convert an exported scalar to an indexed array
declare -x row=front
declare -a row
row[1]=back
/usr/bin/printenv row
echo "$?"
declare -p row
