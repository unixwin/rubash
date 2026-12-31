# Add lowercase and export flags to a readonly value
declare -r shade=Teal
declare -lx shade
echo "$?"
declare -p shade
