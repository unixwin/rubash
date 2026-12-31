# Resolve an integer append through two links
declare -i units=9
declare -n count=units alias1=count
alias1+='2*3'
echo "$units"
