# Reject an empty key expanded in a simple assignment
declare -A memo
key=
memo[$key]=note
echo "after:$?:${#memo[@]}"
