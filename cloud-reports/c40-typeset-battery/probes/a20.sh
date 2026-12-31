# Read split input into an integer array with a prior sparse value
typeset -ai bins=([9]=99)
read -r -a bins <<< '3+4 6*2'
declare -p bins
