# Remove the intermediate reference without removing its referent
leaf=present
declare -n stem=leaf tip=stem
unset -n stem
echo "$leaf/${tip-missing}/${!tip}"
