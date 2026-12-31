# Keep a variable name literal as an associative key
red=4
declare -A swatch
swatch[red]=brick
echo "${!swatch[@]}:${swatch[4]}:${swatch[red]}"
