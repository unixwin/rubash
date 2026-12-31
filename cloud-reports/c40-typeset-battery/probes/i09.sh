# Capture the side effect of a postincrement
row=6
declare -i offset='row++ * 3'
echo "$row/$offset"
