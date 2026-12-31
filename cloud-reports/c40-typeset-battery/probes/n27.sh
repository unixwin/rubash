# Assign through a nameref whose target is an invalid numeric identifier
declare -n pointer
pointer=42
echo "after:$?"
declare -p pointer
