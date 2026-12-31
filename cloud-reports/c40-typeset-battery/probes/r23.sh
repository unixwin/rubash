# Restore the writable global after a readonly local
color=white
f() { declare -r color=black; echo "$color"; }
f
color=green
echo "$?:$color"
