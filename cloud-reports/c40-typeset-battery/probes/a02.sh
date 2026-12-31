# Evaluate a variable name as an arithmetic index
red=4
declare -a swatch
swatch[red]=brick
echo "${!swatch[@]}:${swatch[4]}:${swatch[red]}"
