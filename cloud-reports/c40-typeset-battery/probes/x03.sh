# Distinguish an exported empty string from an absent name
declare -x door=
/usr/bin/printenv door
echo "status=$?"
