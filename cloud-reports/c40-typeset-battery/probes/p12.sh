# Print a scalar containing control bytes
typeset -x payload=$'tab\tline\nreturn\resc\e\001'
declare -p payload
